// Copyright 2018-2026 the Deno authors. MIT license.

//! Hot reload for the desktop runtime under `ende desktop --hmr`.
//!
//! (Ende only.) Watches the source files on disk. When one that the app has
//! loaded changes, the app gets to replace the module through
//! `import.meta.hot`. If that isn't possible, this asks the `ende desktop` that
//! started the app to rebuild and relaunch it. A relaunch alone would run the
//! modules embedded in the library again.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::hash::Hash;
use std::hash::Hasher;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use deno_error::JsErrorBox;
use deno_path_util::fs::canonicalize_path_maybe_not_exists;
use ende_core::HotUpdate;
use ende_core::LocalInspectorSession;
use ende_core::error::CoreError;
use ende_core::futures::FutureExt;
use ende_core::serde_json::{self};
use ende_core::url::Url;
use ende_lib::worker::LibMainWorker;
use notify::RecursiveMode;
use notify::Watcher;
use notify::event::ModifyKind;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::hot::EmbeddedModules;
use crate::hot::HotModule;
use crate::run::SharedModuleLoaderState;

/// Coalesce events that arrive within this window into one update.
/// Editors that save-then-format (or do atomic-rename saves) emit several
/// events per keystroke.
const HMR_DEBOUNCE: Duration = Duration::from_millis(50);

// The same as for `ende watch` (cli/tools/run/hmr.rs).
const RETRY_INTERVAL: Duration = Duration::from_millis(100);
const MAX_RETRIES: usize = 20;
/// How long an update may still take when files change again.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long the program may delay a restart.
const FULL_RELOAD_TIMEOUT: Duration = Duration::from_millis(500);

/// Where the `ende desktop --hmr` that started this app listens for restart
/// requests, and the token it wants (cli/tools/desktop_hmr.rs).
const HMR_ADDR_ENV: &str = "ENDE_DESKTOP_HMR_ADDR";
const HMR_TOKEN_ENV: &str = "ENDE_DESKTOP_HMR_TOKEN";

// Minimal CDP types needed for uncaught errors.
mod cdp {
  use serde::Deserialize;
  use serde_json::Value;

  #[derive(Debug, Deserialize)]
  pub struct Notification {
    pub method: String,
    pub params: Value,
  }

  #[derive(Debug, Deserialize)]
  #[serde(rename_all = "camelCase")]
  pub struct ExceptionThrown {
    pub exception_details: ExceptionDetails,
  }

  #[derive(Debug, Deserialize)]
  #[serde(rename_all = "camelCase")]
  pub struct ExceptionDetails {
    pub text: String,
    pub exception: Option<RemoteObject>,
  }

  #[derive(Debug, Clone, Deserialize)]
  pub struct RemoteObject {
    pub description: Option<String>,
  }

  impl ExceptionDetails {
    pub fn get_message_and_description(&self) -> (String, String) {
      let description = self
        .exception
        .clone()
        .and_then(|ex| ex.description)
        .unwrap_or_else(|| "undefined".to_string());
      (self.text.to_string(), description)
    }
  }
}

/// The `ende desktop --hmr` process that started this app.
pub struct HmrParent {
  addr: SocketAddr,
  token: String,
}

impl HmrParent {
  /// Reads where the parent listens from the environment, and hides those
  /// variables from the app's code and from the processes it starts: whoever
  /// has the token can restart the app. `None` when they aren't set, as in a
  /// packaged app that an app under `--hmr` starts: that one inherits only
  /// `ENDE_DESKTOP_HMR`.
  pub fn from_env() -> Result<Option<Self>, JsErrorBox> {
    let read = |name: &str| {
      let value = std::env::var(name).ok();
      ende_runtime::ende_os::hide_env_var(name);
      value
    };
    let (Some(addr), Some(token)) = (read(HMR_ADDR_ENV), read(HMR_TOKEN_ENV))
    else {
      return Ok(None);
    };
    let addr = addr.parse().map_err(|e| {
      JsErrorBox::generic(format!("{HMR_ADDR_ENV}={addr:?} is invalid: {e}"))
    })?;
    Ok(Some(Self { addr, token }))
  }

  /// Asks for a rebuild and a relaunch. The parent stops this process once
  /// the build has succeeded.
  async fn request_restart(&self) -> std::io::Result<()> {
    let addr = self.addr;
    let token = self.token.clone();
    // On its own task, because the caller may be dropped meanwhile.
    tokio::spawn(async move {
      let mut stream = tokio::net::TcpStream::connect(addr).await?;
      stream.write_all(token.as_bytes()).await
    })
    .await?
  }
}

/// How the desktop runtime reloads the app when its code changes.
pub struct HmrOptions {
  /// The app's directory on disk, which is watched.
  pub watch_dir: PathBuf,
  /// The directory on disk the root of the VFS was made from. It's below
  /// `watch_dir` when all the code is in a subdirectory (`src/main.ts`), and
  /// above it when the app imports code from outside.
  pub source_root: PathBuf,
  pub parent: HmrParent,
  /// Called when modules were replaced, to reload the windows.
  pub on_update: Box<dyn Fn() + Send>,
}

/// Something that can leave the running code out of date.
#[derive(Debug)]
pub(crate) enum HmrEvent {
  /// The app loaded a file. It may have changed on disk since the build, before
  /// this process watched it.
  Loaded(LoadedFile),
  /// A file was written, created or removed.
  Changed(PathBuf),
}

/// A local file that a module loader returned, other than new code from
/// [`crate::hot::HotModules`].
#[derive(Debug)]
pub(crate) struct LoadedFile {
  pub specifier: Url,
  /// Of the source it was loaded from.
  pub hash: u64,
  /// Whether it was embedded at build time, rather than read from disk.
  pub is_embedded: bool,
  /// Whether the app can get new code for it without a build. Not so in
  /// workers, and for files loaded as data.
  pub is_replaceable: bool,
}

/// A file the app has loaded, maybe as several modules.
struct LoadedModule {
  specifiers: BTreeSet<Url>,
  embedded: bool,
  /// Whether all of them are.
  replaceable: bool,
  hash: u64,
}

pub(crate) fn hash_source(source: &[u8]) -> u64 {
  let mut hasher = std::hash::DefaultHasher::new();
  source.hash(&mut hasher);
  hasher.finish()
}

/// Whether the app doesn't run what's on disk (`None`: the file is
/// gone) in place of `module`, `None` if it hasn't loaded the file. In a
/// framework project those are the frontend's, which its dev server reloads.
fn is_out_of_date(
  module: Option<&LoadedModule>,
  on_disk: Option<&[u8]>,
) -> bool {
  match (module, on_disk) {
    (None, _) => false,
    // Dev servers import files they generate and delete at once (Vite's
    // `vite.config.ts.timestamp-*.mjs`). Restarting for those never ends.
    (Some(module), None) => module.embedded,
    // Not on every write: saving without a change, or a tool writing the
    // same output again, leaves the running code up to date.
    (Some(module), Some(source)) => module.hash != hash_source(source),
  }
}

/// Whether `path`, relative to the watched directory, is where tools keep
/// what they install or generate (`node_modules`, `.next`, `.svelte-kit`).
fn is_tool_output(path: &Path) -> bool {
  path.components().any(|component| {
    let name = component.as_os_str().to_string_lossy();
    name == "node_modules" || name.starts_with('.')
  })
}

/// Reports the uncaught errors that the inspector tells about.
fn report_exception(
  exception_tx: &mpsc::UnboundedSender<JsErrorBox>,
  msg: ende_core::InspectorMsg,
) {
  // The reply to `Runtime.enable` says nothing of interest.
  if let ende_core::InspectorMsgKind::Message(_) = msg.kind {
    return;
  }
  // Notifications: drop on parse failure rather than panic — the
  // inspector can ship payload shapes we don't model.
  let notification =
    match serde_json::from_str::<cdp::Notification>(&msg.content) {
      Ok(notification) => notification,
      Err(e) => {
        log::debug!("HMR: failed to parse CDP notification: {}", e);
        return;
      }
    };
  if notification.method != "Runtime.exceptionThrown" {
    return;
  }
  match serde_json::from_value::<cdp::ExceptionThrown>(notification.params) {
    Ok(exception_thrown) => {
      let (message, description) = exception_thrown
        .exception_details
        .get_message_and_description();
      let _ = exception_tx
        .send(JsErrorBox::generic(format!("{} {}", message, description)));
    }
    Err(e) => log::debug!("HMR: malformed Runtime.exceptionThrown: {}", e),
  }
}

/// What to do about changed files.
#[derive(Debug, PartialEq, Eq)]
enum Decision {
  Nothing,
  /// Try to replace these modules in the running app.
  Update(Vec<Url>),
  /// Rebuild and relaunch the app, for this reason.
  Restart(String),
}

/// Knows which files the app has loaded, and whether it runs what's in them.
struct LoadedFiles {
  watch_dir: PathBuf,
  embedded: EmbeddedModules,
  /// By their path on disk.
  loaded: HashMap<PathBuf, LoadedModule>,
  /// Those of `loaded` that a restart was requested for.
  out_of_date: HashSet<PathBuf>,
  /// Those of `loaded` whose new source isn't in use, because it failed or
  /// because the app couldn't be updated yet.
  unapplied: HashMap<PathBuf, Vec<u8>>,
}

impl LoadedFiles {
  fn take_in(&mut self, events: Vec<HmrEvent>) -> Decision {
    let mut changed = BTreeSet::new();
    let mut file_changed = false;
    let mut restart = None;
    for event in events {
      match event {
        HmrEvent::Loaded(file) => {
          if let Some(path) = self.add(file)
            && let Ok(source) = read_source(&path)
            && is_out_of_date(self.loaded.get(&path), source.as_deref())
          {
            restart =
              Some(format!("{} changed since the build", path.display()));
            self.out_of_date.insert(path);
          }
        }
        HmrEvent::Changed(path) => {
          let path = canonicalize_or_same(path);
          if self.loaded.contains_key(&path) {
            changed.insert(path);
          } else {
            file_changed |= self.is_source(&path);
          }
        }
      }
    }
    file_changed |= !changed.is_empty();

    let mut updated = vec![];
    let mut reverted = false;
    for path in changed {
      let module = &self.loaded[&path];
      let source = match read_source(&path) {
        Ok(source) => source,
        Err(e) => {
          log::warn!("HMR: failed to read {}: {}", path.display(), e);
          continue;
        }
      };
      if !is_out_of_date(Some(module), source.as_deref()) {
        self.out_of_date.remove(&path);
        reverted |= self.unapplied.remove(&path).is_some();
        continue;
      }
      match source {
        Some(source) if module.replaceable => {
          // Unless it was saved again without a change.
          if self.unapplied.get(&path) != Some(&source) {
            updated.extend(module.specifiers.iter().cloned());
            self.unapplied.insert(path, source);
          }
        }
        source => {
          let what = match source {
            Some(_) => "changed",
            None => "was removed",
          };
          restart = Some(format!("{} {what}", path.display()));
          self.out_of_date.insert(path);
        }
      }
    }
    if reverted {
      // It may be what held back the others.
      updated = self.unapplied_modules();
    }

    // While modules are out of date, the last build failed (or still runs).
    // The fix may be in a file that isn't loaded, such as a new import with a
    // syntax error, so any change is a reason to try again.
    if restart.is_none() && file_changed && !self.out_of_date.is_empty() {
      restart = Some("the last build is out of date".to_string());
    }
    match restart {
      Some(reason) => {
        self.give_up();
        Decision::Restart(reason)
      }
      None if updated.is_empty() => Decision::Nothing,
      None => Decision::Update(updated),
    }
  }

  /// Returns the path of the file if this may be news about it.
  fn add(&mut self, file: LoadedFile) -> Option<PathBuf> {
    let path = self.module_path(&file)?;
    let known = self.loaded.get(&path);
    let is_news = known.is_none_or(|known| known.hash != file.hash);
    let mut module = LoadedModule {
      specifiers: BTreeSet::from([file.specifier]),
      embedded: file.is_embedded,
      replaceable: file.is_replaceable,
      hash: file.hash,
    };
    if let Some(known) = known {
      module.specifiers.extend(known.specifiers.iter().cloned());
      module.replaceable &= known.replaceable;
    }
    self.loaded.insert(path.clone(), module);
    is_news.then_some(path)
  }

  /// The path on disk of a loaded file. `None` for one that a change doesn't
  /// restart the app for.
  fn module_path(&self, file: &LoadedFile) -> Option<PathBuf> {
    let path = file.specifier.to_file_path().ok()?;
    if file.is_embedded {
      return Some(canonicalize_or_same(self.embedded.path_on_disk(&path)?));
    }
    // Modules the import map resolves are read from disk under --hmr, and so
    // is what a framework's dev server imports. What that server generates
    // is its own to reload.
    let path = canonicalize_or_same(path);
    let relative = path.strip_prefix(&self.watch_dir).ok()?;
    if is_tool_output(relative) {
      return None;
    }
    Some(path)
  }

  /// Whether the app may start to use the file at `path` when it's rebuilt.
  fn is_source(&self, path: &Path) -> bool {
    has_source_extension(path)
      && path
        .strip_prefix(&self.watch_dir)
        .is_ok_and(|relative| !is_tool_output(relative))
  }

  /// Whether the file at `path` is loaded and has a content that this doesn't
  /// know yet.
  fn is_unseen(&self, path: PathBuf) -> bool {
    let path = canonicalize_or_same(path);
    read_source(&path).is_ok_and(|source| {
      is_out_of_date(self.loaded.get(&path), source.as_deref())
        && self.unapplied.get(&path) != source.as_ref()
    })
  }

  fn unapplied_modules(&self) -> Vec<Url> {
    self
      .unapplied
      .keys()
      .flat_map(|path| self.loaded[path].specifiers.iter().cloned())
      .collect()
  }

  /// The new code of all that is unapplied, or why the app has to restart.
  /// `running` are the modules that it runs.
  fn new_code(
    &self,
    running: &HashSet<Url>,
  ) -> Result<Vec<(Url, HotModule)>, String> {
    let mut modules = vec![];
    for (path, source) in &self.unapplied {
      for specifier in &self.loaded[path].specifiers {
        let module = self.embedded.new_code(specifier, source)?;
        modules.push((specifier.clone(), module));
      }
    }
    // A build would only report the same error.
    if modules.iter().all(|(_, module)| module.code.is_ok()) {
      self.embedded.check_imports(&modules, running)?;
    }
    Ok(modules)
  }

  /// To be called when the app runs the new code.
  fn applied(&mut self) {
    for (path, source) in self.unapplied.drain() {
      if let Some(module) = self.loaded.get_mut(&path) {
        module.hash = hash_source(&source);
      }
    }
  }

  /// To be called when the app has to restart.
  fn give_up(&mut self) {
    let unapplied = self.unapplied.drain().map(|(path, _)| path);
    self.out_of_date.extend(unapplied);
  }
}

/// `None` if there is no such file.
fn read_source(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
  match std::fs::read(path) {
    Ok(source) => Ok(Some(source)),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
    Err(e) => Err(e),
  }
}

struct Retry {
  count: usize,
  /// Whether it is about changed files, not only about `invalidate()`.
  has_files: bool,
}

/// Desktop HMR runner. Watches source files, updates the app when one of them
/// that it has loaded changes, and asks for a restart if it can't be updated.
pub struct DesktopHmrRunner {
  _session: LocalInspectorSession,
  event_rx: mpsc::UnboundedReceiver<HmrEvent>,
  exception_rx: mpsc::UnboundedReceiver<JsErrorBox>,
  /// Received, but not dealt with yet.
  events: Vec<HmrEvent>,
  files: LoadedFiles,
  retry: Option<Retry>,
  parent: HmrParent,
  on_update: Box<dyn Fn() + Send>,
  _watcher: notify::RecommendedWatcher,
  /// Optional sender to dispatch errors as DesktopEvents for the error reporter.
  desktop_event_tx: Option<crate::desktop::DesktopEventSender>,
}

/// Without the `\\?\` prefix on Windows, which the paths from URLs don't have.
/// Of a removed file, the directory is canonicalized.
fn canonicalize_or_same(path: PathBuf) -> PathBuf {
  let sys = sys_traits::impls::RealSys;
  canonicalize_path_maybe_not_exists(&sys, &path).unwrap_or(path)
}

impl DesktopHmrRunner {
  /// Runs until dropped, while the main module is loading or awaiting. Until
  /// that is done, the app can't be updated.
  pub async fn run_during_load(&mut self) {
    loop {
      self.wait().await;
      let events = std::mem::take(&mut self.events);
      let reason = match self.files.take_in(events) {
        Decision::Nothing => continue,
        Decision::Update(modules) => {
          self.files.give_up();
          format!("{} changed while the app was starting", modules[0])
        }
        Decision::Restart(reason) => reason,
      };
      self.request_restart(&reason).await;
    }
  }

  /// Like [`LibMainWorker::run_event_loop`], and updates the app meanwhile.
  pub async fn run_event_loop(
    &mut self,
    worker: &mut LibMainWorker,
  ) -> Result<(), CoreError> {
    loop {
      let invalidated = worker.js_runtime().hot_invalidated();
      tokio::select! {
        biased;
        result = worker.run_event_loop(false) => {
          result?;
          let is_invalidated =
            worker.js_runtime().hot_invalidated().now_or_never().is_some();
          if !is_invalidated || self.retry.is_some() {
            return Ok(());
          }
        }
        () = self.wait() => {}
        () = invalidated, if self.retry.is_none() => {}
        () = tokio::time::sleep(RETRY_INTERVAL), if self.retry.is_some() => {}
      }
      let events = std::mem::take(&mut self.events);
      let changed = match self.files.take_in(events) {
        // Not without a reason: after a failed build, a call without changes
        // asks for a restart again.
        Decision::Nothing
          if self.retry.is_none()
            && worker
              .js_runtime()
              .hot_invalidated()
              .now_or_never()
              .is_none() =>
        {
          continue;
        }
        Decision::Nothing => vec![],
        Decision::Update(modules) => modules,
        Decision::Restart(reason) => {
          self.restart(worker, &reason).await?;
          continue;
        }
      };
      self.update(worker, changed).await?;
    }
  }

  /// Waits until files were loaded or changed, and puts that in `events`.
  /// Nothing is lost if the future is dropped.
  async fn wait(&mut self) {
    while self.events.is_empty() {
      tokio::select! {
        biased;
        Some(err) = self.exception_rx.recv() => {
          log::error!("HMR exception: {}", err);
          if let Some(tx) = &self.desktop_event_tx {
            tx.send(crate::desktop::DesktopEvent::RuntimeError {
              message: err.to_string(),
              stack: None,
            });
          }
        }
        event = next_event(&mut self.event_rx, &self.files) => {
          self.events.push(event);
        }
      }
    }
    // Coalesce a burst of events (e.g. save-then-format) into a single
    // pass. Ends as soon as the channel quiets down for HMR_DEBOUNCE. Loaded
    // files are compared with the disk at once, before they can change again.
    while self
      .events
      .iter()
      .any(|e| matches!(e, HmrEvent::Changed(_)))
      && let Ok(event) = tokio::time::timeout(
        HMR_DEBOUNCE,
        next_event(&mut self.event_rx, &self.files),
      )
      .await
    {
      self.events.push(event);
    }
  }

  /// Follows the documentation of `JsRuntime::apply_hot_update`. `changed` are
  /// the modules that changed since the last call, if any.
  async fn update(
    &mut self,
    worker: &mut LibMainWorker,
    changed: Vec<Url>,
  ) -> Result<(), CoreError> {
    let has_files =
      !changed.is_empty() || self.retry.as_ref().is_some_and(|r| r.has_files);
    let mut undo = None;
    let mut syntax_error = None;
    let mut is_running = false;
    if has_files {
      let running = worker.js_runtime().loaded_module_specifiers();
      let running = running.into_iter().collect();
      let modules = match self.files.new_code(&running) {
        Ok(modules) => modules,
        Err(reason) => return self.restart(worker, &reason).await,
      };
      syntax_error = modules
        .iter()
        .find_map(|(_, m)| m.code.as_ref().err().cloned());
      is_running = modules.iter().any(|(s, _)| running.contains(s));
      undo = self.hot().map(|hot| hot.replace(modules));
    }

    let result = tokio::select! {
      biased;
      result = worker.js_runtime().apply_hot_update(&changed) => result?,
      () = async {
        self.wait_for_unseen().await;
        tokio::time::sleep(UPDATE_TIMEOUT).await;
      } => HotUpdate::Restart {
        reason: "files changed again while an update was still running"
          .to_string(),
      },
    };
    // Unless all of it is in use.
    let source_mapper = worker.js_runtime().source_mapper();
    let undo_update = |runner: &Self| {
      if let (Some(hot), Some(undo)) = (runner.hot(), undo) {
        hot.undo(undo);
        // The app may have made stack traces since the update failed.
        source_mapper.borrow_mut().clear_caches();
      }
    };
    match result {
      HotUpdate::Updated(modules) => {
        self.retry = None;
        // At least one module runs again unless the new code failed, which the
        // app has reported. If none of them runs any more, the new code is for
        // when they are imported again.
        let has_failed = modules.is_empty() && is_running;
        if has_failed {
          undo_update(self);
        } else {
          if let Some(error) = syntax_error {
            log::error!("HMR: {error}");
          }
          if has_files {
            self.files.applied();
          }
        }
        for module in &modules {
          worker.dispatch_hmr_event(module)?;
          let message = format!("HMR: replaced {module}");
          log::info!("{}", self.files.embedded.name_on_disk(&message));
        }
        if !modules.is_empty() {
          (self.on_update)();
        }
      }
      HotUpdate::Retry { reason } => {
        undo_update(self);
        let count = self.retry.as_ref().map_or(0, |retry| retry.count) + 1;
        if count > MAX_RETRIES {
          return self.restart(worker, &reason).await;
        }
        self.retry = Some(Retry { count, has_files });
      }
      HotUpdate::Restart { reason } => {
        undo_update(self);
        match syntax_error {
          // The build would fail as well.
          Some(error) => {
            self.retry = None;
            log::error!("HMR: {error}\nThe app keeps running its old code.");
          }
          None => return self.restart(worker, &reason).await,
        }
      }
    }
    Ok(())
  }

  fn hot(&self) -> Option<&crate::hot::HotModules> {
    self.files.embedded.shared.hot.as_ref()
  }

  /// Waits until a loaded file changes again during an update.
  async fn wait_for_unseen(&mut self) {
    loop {
      let event = next_event(&mut self.event_rx, &self.files).await;
      let is_unseen = match &event {
        HmrEvent::Loaded(_) => false,
        HmrEvent::Changed(path) => self.files.is_unseen(path.clone()),
      };
      self.events.push(event);
      if is_unseen {
        return;
      }
    }
  }

  async fn restart(
    &mut self,
    worker: &mut LibMainWorker,
    reason: &str,
  ) -> Result<(), CoreError> {
    self.retry = None;
    self.files.give_up();
    if let Ok(result) = tokio::time::timeout(
      FULL_RELOAD_TIMEOUT,
      worker.js_runtime().dispatch_hot_full_reload(),
    )
    .await
    {
      result?;
    }
    self.request_restart(reason).await;
    Ok(())
  }

  async fn request_restart(&self, reason: &str) {
    let reason = self.files.embedded.name_on_disk(reason);
    log::info!("HMR: {reason}, restarting the app");
    if let Err(e) = self.parent.request_restart().await {
      log::error!("HMR: could not ask for a restart: {}", e);
    }
  }
}

/// Receives the next event that matters: files that are neither code nor loaded
/// may change all the time, such as a database of the app.
async fn next_event(
  event_rx: &mut mpsc::UnboundedReceiver<HmrEvent>,
  files: &LoadedFiles,
) -> HmrEvent {
  while let Some(event) = event_rx.recv().await {
    match &event {
      HmrEvent::Changed(path)
        if !has_source_extension(path)
          && !files
            .loaded
            .contains_key(&canonicalize_or_same(path.clone())) => {}
      _ => return event,
    }
  }
  // The module loader has a sender.
  std::future::pending().await
}

fn has_source_extension(path: &Path) -> bool {
  let ext = path.extension().and_then(|e| e.to_str());
  matches!(ext, Some("js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs"))
}

/// Watches `watch_dir`, and sends each change of a file to `event_tx`.
fn watch_sources(
  watch_dir: &Path,
  event_tx: mpsc::UnboundedSender<HmrEvent>,
) -> Result<notify::RecommendedWatcher, JsErrorBox> {
  let mut watcher =
    notify::recommended_watcher(move |res: Result<notify::Event, _>| {
      let Ok(event) = res else {
        return;
      };
      // Metadata-only modifications (chmod, touch) are pure noise.
      match event.kind {
        notify::EventKind::Modify(ModifyKind::Metadata(_)) => return,
        notify::EventKind::Create(_)
        | notify::EventKind::Modify(_)
        | notify::EventKind::Remove(_) => {}
        _ => return,
      }
      for path in event.paths {
        let _ = event_tx.send(HmrEvent::Changed(path));
      }
    })
    .map_err(|e| JsErrorBox::generic(e.to_string()))?;

  watcher
    .watch(watch_dir, RecursiveMode::Recursive)
    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
  Ok(watcher)
}

/// Set up HMR for the desktop runtime. Returns a runner that runs the event
/// loop. `event_rx` receives from the `hot` of `loader_state`, with which
/// `worker` loads its modules.
pub(crate) fn setup_desktop_hmr(
  worker: &mut LibMainWorker,
  options: HmrOptions,
  loader_state: Arc<SharedModuleLoaderState>,
  event_rx: mpsc::UnboundedReceiver<HmrEvent>,
) -> Result<DesktopHmrRunner, JsErrorBox> {
  let event_tx = loader_state.hot.as_ref().unwrap().event_tx.clone();
  let watcher = watch_sources(&options.watch_dir, event_tx)?;
  // Only the inspector tells about errors that the app doesn't handle itself.
  let (exception_tx, exception_rx) = mpsc::unbounded_channel();
  let cb = Box::new(move |msg| report_exception(&exception_tx, msg));
  let mut session = worker.create_inspector_session(cb);
  session.post_message::<()>(0, "Runtime.enable", None);

  // Extract the desktop event sender from OpState if available, so HMR
  // errors can be dispatched as DesktopEvent::RuntimeError.
  let desktop_event_tx = worker
    .js_runtime()
    .op_state()
    .borrow()
    .try_borrow::<crate::desktop::DesktopEventSender>()
    .cloned();

  Ok(DesktopHmrRunner {
    _session: session,
    event_rx,
    exception_rx,
    events: vec![],
    files: LoadedFiles {
      watch_dir: canonicalize_or_same(options.watch_dir),
      embedded: EmbeddedModules {
        shared: loader_state,
        source_root: canonicalize_or_same(options.source_root),
      },
      loaded: Default::default(),
      out_of_date: Default::default(),
      unapplied: Default::default(),
    },
    retry: None,
    parent: options.parent,
    on_update: options.on_update,
    _watcher: watcher,
    desktop_event_tx,
  })
}

#[cfg(test)]
mod tests;
