// Copyright 2018-2026 the Deno authors. MIT license.

//! Hot reload for the desktop runtime under `ende desktop --hmr`.
//!
//! (Ende only.) Watches the source files on disk and, when one that V8 has
//! loaded changes, asks the `ende desktop` that started the app to rebuild
//! and relaunch it. V8 15.8 removed `Debugger.setScriptSource`, so code can't
//! be replaced in place, and a relaunch alone would run the modules embedded
//! in the library again.

use std::collections::HashMap;
use std::collections::HashSet;
use std::hash::Hash;
use std::hash::Hasher;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicI32;
use std::time::Duration;

use deno_error::JsErrorBox;
use ende_core::LocalInspectorSession;
use ende_core::serde_json::{self};
use ende_core::url::Url;
use notify::RecursiveMode;
use notify::Watcher;
use notify::event::ModifyKind;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::file_system::FileBackedVfs;

/// Coalesce events that arrive within this window into one restart request.
/// Editors that save-then-format (or do atomic-rename saves) emit several
/// events per keystroke.
const HMR_DEBOUNCE: Duration = Duration::from_millis(50);

/// Where the `ende desktop --hmr` that started this app listens for restart
/// requests, and the token it wants (cli/tools/desktop_hmr.rs).
const HMR_ADDR_ENV: &str = "ENDE_DESKTOP_HMR_ADDR";
const HMR_TOKEN_ENV: &str = "ENDE_DESKTOP_HMR_TOKEN";

static NEXT_MSG_ID: AtomicI32 = AtomicI32::new(0);
fn next_id() -> i32 {
  NEXT_MSG_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

// Minimal CDP types needed for HMR.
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
  pub struct ScriptParsed {
    pub url: String,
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
    let mut stream = tokio::net::TcpStream::connect(self.addr).await?;
    stream.write_all(self.token.as_bytes()).await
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
}

/// Something that can leave the running code out of date.
#[derive(Debug)]
enum HmrEvent {
  /// V8 loaded the module with this URL. It may have changed on disk since
  /// the build, before this process watched it.
  Loaded(String),
  /// A file was written, created or removed.
  Changed(PathBuf),
}

/// A module V8 has loaded.
struct LoadedModule {
  /// Whether it was embedded at build time, rather than read from disk.
  embedded: bool,
  /// Of the source it was loaded from.
  hash: u64,
}

fn hash_source(source: &[u8]) -> u64 {
  let mut hasher = std::hash::DefaultHasher::new();
  source.hash(&mut hasher);
  hasher.finish()
}

/// Whether the app must restart to run what's on disk (`None`: the file is
/// gone) in place of `module`, `None` if V8 hasn't loaded the file. In a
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

/// Collects what the inspector reports.
#[derive(Clone)]
struct HmrState {
  exception_tx: mpsc::UnboundedSender<JsErrorBox>,
  event_tx: mpsc::UnboundedSender<HmrEvent>,
}

impl HmrState {
  fn callback(&self, msg: ende_core::InspectorMsg) {
    // The replies to the two `enable` messages say nothing of interest.
    if let ende_core::InspectorMsgKind::Message(_) = msg.kind {
      return;
    }
    // Notifications: drop on parse failure rather than panic — the
    // inspector can ship payload shapes we don't model.
    match serde_json::from_str::<cdp::Notification>(&msg.content) {
      Ok(notification) => self.handle_notification(notification),
      Err(e) => log::debug!("HMR: failed to parse CDP notification: {}", e),
    }
  }

  fn handle_notification(&self, notification: cdp::Notification) {
    if notification.method == "Runtime.exceptionThrown" {
      let exception_thrown = match serde_json::from_value::<cdp::ExceptionThrown>(
        notification.params,
      ) {
        Ok(v) => v,
        Err(e) => {
          log::debug!("HMR: malformed Runtime.exceptionThrown: {}", e);
          return;
        }
      };
      let (message, description) = exception_thrown
        .exception_details
        .get_message_and_description();
      let _ = self
        .exception_tx
        .send(JsErrorBox::generic(format!("{} {}", message, description)));
    } else if notification.method == "Debugger.scriptParsed" {
      let params = match serde_json::from_value::<cdp::ScriptParsed>(
        notification.params,
      ) {
        Ok(v) => v,
        Err(e) => {
          log::debug!("HMR: malformed Debugger.scriptParsed: {}", e);
          return;
        }
      };
      if params.url.starts_with("file://") {
        let _ = self.event_tx.send(HmrEvent::Loaded(params.url));
      }
    }
  }
}

/// Desktop HMR runner. Watches source files and asks for a restart when a
/// loaded module changes.
pub struct DesktopHmrRunner {
  session: LocalInspectorSession,
  event_rx: mpsc::UnboundedReceiver<HmrEvent>,
  exception_rx: mpsc::UnboundedReceiver<JsErrorBox>,
  /// The directory being watched on disk (original source location).
  watch_dir: PathBuf,
  /// See [`HmrOptions::source_root`].
  source_root: PathBuf,
  /// The embedded modules, under URLs below its root.
  vfs: Arc<FileBackedVfs>,
  /// The modules V8 has loaded, by their path on disk.
  loaded: HashMap<PathBuf, LoadedModule>,
  /// Those of `loaded` that are out of date.
  out_of_date: HashSet<PathBuf>,
  parent: HmrParent,
  _watcher: notify::RecommendedWatcher,
  /// Optional sender to dispatch errors as DesktopEvents for the error reporter.
  desktop_event_tx: Option<crate::desktop::DesktopEventSender>,
}

#[allow(
  clippy::disallowed_methods,
  reason = "endert has no canonicalize helper; falls back to the original path"
)]
fn canonicalize_or_same(path: PathBuf) -> PathBuf {
  path.canonicalize().unwrap_or(path)
}

impl DesktopHmrRunner {
  fn start(&mut self) {
    self
      .session
      .post_message::<()>(next_id(), "Debugger.enable", None);
    self
      .session
      .post_message::<()>(next_id(), "Runtime.enable", None);
  }

  /// Runs until dropped.
  pub async fn run(&mut self) {
    loop {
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

        Some(first) = self.event_rx.recv() => {
          // Coalesce a burst of events (e.g. save-then-format) into a single
          // pass. Ends as soon as the channel quiets down for HMR_DEBOUNCE.
          let mut events = vec![first];
          while let Ok(Some(event)) =
            tokio::time::timeout(HMR_DEBOUNCE, self.event_rx.recv()).await
          {
            events.push(event);
          }
          self.handle_events(events).await;
        }
      }
    }
  }

  async fn handle_events(&mut self, events: Vec<HmrEvent>) {
    let mut paths = HashSet::new();
    let mut file_changed = false;
    for event in events {
      match event {
        HmrEvent::Loaded(url) => {
          let Some((path, embedded)) = self.module_path(&url) else {
            continue;
          };
          let source = match embedded {
            Some(source) => Some((true, source)),
            None => tokio::fs::read(&path).await.ok().map(|s| (false, s)),
          };
          if let Some((embedded, source)) = source {
            let hash = hash_source(&source);
            let module = LoadedModule { embedded, hash };
            self.loaded.insert(path.clone(), module);
            paths.insert(path);
          }
        }
        HmrEvent::Changed(path) => {
          let path = canonicalize_or_same(path);
          file_changed |= path
            .strip_prefix(&self.watch_dir)
            .is_ok_and(|relative| !is_tool_output(relative));
          paths.insert(path);
        }
      }
    }

    let mut newly_out_of_date = false;
    for path in paths {
      let module = self.loaded.get(&path);
      if module.is_none() {
        continue;
      }
      let on_disk = match tokio::fs::read(&path).await {
        Ok(source) => Some(source),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
          log::warn!("HMR: failed to read {}: {}", path.display(), e);
          continue;
        }
      };
      if is_out_of_date(module, on_disk.as_deref()) {
        log::info!(
          "HMR: {} {}, restarting the app",
          path.display(),
          if on_disk.is_some() {
            "changed"
          } else {
            "was removed"
          },
        );
        self.out_of_date.insert(path);
        newly_out_of_date = true;
      } else {
        self.out_of_date.remove(&path);
      }
    }

    // While modules are out of date, the last build failed (or still runs).
    // The fix may be in a file V8 hasn't loaded, such as a new import with a
    // syntax error, so any change is a reason to try again.
    if (newly_out_of_date || (file_changed && !self.out_of_date.is_empty()))
      && let Err(e) = self.parent.request_restart().await
    {
      log::error!("HMR: could not ask for a restart: {}", e);
    }
  }

  /// The path on disk of the module V8 knows as `url`, and its source if
  /// it's embedded. `None` for a module a change doesn't restart the app for.
  fn module_path(&self, url: &str) -> Option<(PathBuf, Option<Vec<u8>>)> {
    let path = Url::parse(url).ok()?.to_file_path().ok()?;
    if let Ok(relative) = path.strip_prefix(self.vfs.root()) {
      let entry = self.vfs.file_entry(&path).ok()?;
      let source = self.vfs.read_file_all(entry).ok()?.into_owned();
      let path = canonicalize_or_same(self.source_root.join(relative));
      return Some((path, Some(source)));
    }
    // Modules the import map resolves are read from disk under --hmr, and so
    // is what a framework's dev server imports. What that server generates
    // is its own to reload.
    let path = canonicalize_or_same(path);
    let relative = path.strip_prefix(&self.watch_dir).ok()?;
    if is_tool_output(relative) {
      return None;
    }
    Some((path, None))
  }
}

/// Watches `watch_dir`, and sends each change of a source file to `event_tx`.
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
        if let Some(ext) = path.extension().and_then(|e| e.to_str())
          && matches!(ext, "js" | "ts" | "jsx" | "tsx" | "mjs" | "cjs")
        {
          let _ = event_tx.send(HmrEvent::Changed(path));
        }
      }
    })
    .map_err(|e| JsErrorBox::generic(e.to_string()))?;

  watcher
    .watch(watch_dir, RecursiveMode::Recursive)
    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
  Ok(watcher)
}

/// Set up HMR for the desktop runtime. Returns a runner that should be
/// polled concurrently with the event loop. `vfs` holds the embedded modules.
pub fn setup_desktop_hmr(
  worker: &mut ende_lib::worker::LibMainWorker,
  options: HmrOptions,
  vfs: Arc<FileBackedVfs>,
) -> Result<DesktopHmrRunner, JsErrorBox> {
  let (exception_tx, exception_rx) = mpsc::unbounded_channel();
  let (event_tx, event_rx) = mpsc::unbounded_channel();
  let watcher = watch_sources(&options.watch_dir, event_tx.clone())?;
  let state = HmrState {
    exception_tx,
    event_tx,
  };
  let cb = Box::new(move |msg| state.callback(msg));
  let session = worker.create_inspector_session(cb);

  // Extract the desktop event sender from OpState if available, so HMR
  // errors can be dispatched as DesktopEvent::RuntimeError.
  let desktop_event_tx = worker
    .js_runtime()
    .op_state()
    .borrow()
    .try_borrow::<crate::desktop::DesktopEventSender>()
    .cloned();

  let mut runner = DesktopHmrRunner {
    session,
    event_rx,
    exception_rx,
    watch_dir: canonicalize_or_same(options.watch_dir),
    source_root: canonicalize_or_same(options.source_root),
    vfs,
    loaded: HashMap::new(),
    out_of_date: HashSet::new(),
    parent: options.parent,
    _watcher: watcher,
    desktop_event_tx,
  };
  runner.start();
  Ok(runner)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn module(embedded: bool, source: &[u8]) -> LoadedModule {
    LoadedModule {
      embedded,
      hash: hash_source(source),
    }
  }

  #[test]
  fn changed_loaded_module_is_out_of_date() {
    assert!(is_out_of_date(Some(&module(true, b"old")), Some(b"new")));
    assert!(is_out_of_date(Some(&module(false, b"old")), Some(b"new")));
  }

  #[test]
  fn file_v8_has_not_loaded_is_ignored() {
    assert!(!is_out_of_date(None, Some(b"new")));
    assert!(!is_out_of_date(None, None));
  }

  #[test]
  fn removed_embedded_module_is_out_of_date() {
    assert!(is_out_of_date(Some(&module(true, b"old")), None));
  }

  #[test]
  fn removed_temporary_module_is_ignored() {
    assert!(!is_out_of_date(Some(&module(false, b"old")), None));
  }

  #[test]
  fn module_saved_without_a_change_is_up_to_date() {
    assert!(!is_out_of_date(Some(&module(true, b"same")), Some(b"same")));
  }

  #[test]
  fn tool_output_is_told_by_its_directory() {
    assert!(is_tool_output(Path::new(".next/server/page.js")));
    assert!(is_tool_output(Path::new(
      "web/node_modules/.vite-temp/a.mjs"
    )));
    assert!(!is_tool_output(Path::new("src/main.ts")));
  }
}
