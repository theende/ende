// Copyright 2018-2026 the Deno authors. MIT license.

//! Hot module replacement for `ende watch` and `--watch-hmr`: tells a running
//! program about changed files, through `import.meta.hot`. (Ende only.)

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use ende_core::HotUpdate;
use ende_core::ModuleSpecifier;
use ende_core::error::CoreError;
use ende_core::error::CoreErrorKind;
use ende_core::futures::FutureExt;
use ende_core::serde_json;
use ende_lib::worker::LibMainWorker;
use ende_runtime::ende_os::WatcherExited;
use ende_runtime::ende_permissions::PermissionsContainer;
use tokio::select;
use tokio::sync::broadcast;

use crate::module_loader::HotGraph;
use crate::module_loader::HotGraphUpdate;
use crate::util::file_watcher::WatcherCommunicator;
use crate::util::file_watcher::WatcherRestartMode;
use crate::util::fs::canonicalize_path;

const RETRY_INTERVAL: Duration = Duration::from_millis(100);
const MAX_RETRIES: usize = 20;
/// How long an update may still take when files change again.
const UPDATE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long the program may delay a restart.
const FULL_RELOAD_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct HmrOptions {
  pub watcher: Arc<WatcherCommunicator>,
  pub graph: HotGraph,
  /// Watched files that aren't modules, such as the config file.
  pub other_paths: Vec<PathBuf>,
}

/// Runs the event loop of a program and updates its modules when files change.
/// Asks the file watcher for a restart when that isn't possible.
pub struct HmrRunner {
  watcher: Arc<WatcherCommunicator>,
  graph: HotGraph,
  other_paths: Vec<PathBuf>,
  entry_points: Vec<ModuleSpecifier>,
  permissions: PermissionsContainer,
  changes: Changes,
  /// Changed modules whose new code isn't in use, because it failed or because
  /// the program couldn't be updated yet.
  unapplied: BTreeSet<ModuleSpecifier>,
  /// Files that `unapplied` would add to the program. The fix may be in them.
  awaited: Vec<ModuleSpecifier>,
  retry: Option<Retry>,
  is_restarting: bool,
}

struct Retry {
  count: usize,
  /// Whether it is about changed files, not only about `invalidate()`.
  has_files: bool,
}

enum Outcome {
  Continue,
  Restart(String),
}

impl HmrRunner {
  /// `entry_points` are the modules named on the command line.
  pub fn new(
    options: HmrOptions,
    entry_points: Vec<ModuleSpecifier>,
    permissions: PermissionsContainer,
  ) -> Self {
    Self {
      changes: Changes::new(options.watcher.subscribe_to_changed_paths()),
      watcher: options.watcher,
      graph: options.graph,
      other_paths: options
        .other_paths
        .into_iter()
        .filter(|path| path.exists())
        .collect(),
      entry_points,
      permissions,
      unapplied: Default::default(),
      awaited: Default::default(),
      retry: None,
      is_restarting: false,
    }
  }

  /// Like [`LibMainWorker::run_event_loop`].
  pub async fn run_event_loop(
    &mut self,
    worker: &mut LibMainWorker,
  ) -> Result<(), CoreError> {
    if !self.is_restarting {
      self.watcher.change_restart_mode(WatcherRestartMode::Manual);
      let result = self.run_until_restart(worker).await;
      // Whether the program finished or failed, the next change starts it.
      self
        .watcher
        .change_restart_mode(WatcherRestartMode::Automatic);
      self.changes.receive_pending();
      if self.is_restarting || !self.changes.is_empty() || self.retry.is_some()
      {
        self.is_restarting = true;
        let _ = self.watcher.force_restart();
      }
      if result.is_err() || !self.is_restarting {
        return result;
      }
    }
    // The watcher drops the program, maybe after it has handled a signal.
    worker.run_event_loop(false).await
  }

  /// Returns when the program finished or needs to be restarted.
  async fn run_until_restart(
    &mut self,
    worker: &mut LibMainWorker,
  ) -> Result<(), CoreError> {
    loop {
      // There are some left if they arrived near the end of the last update.
      if self.changes.is_empty() {
        let invalidated = worker.js_runtime().hot_invalidated();
        select! {
          biased;
          result = worker.run_event_loop(false) => {
            result?;
            let is_invalidated =
              worker.js_runtime().hot_invalidated().now_or_never().is_some();
            if !is_invalidated || self.retry.is_some() {
              return Ok(());
            }
          }
          _ = self.changes.wait() => {}
          _ = invalidated, if self.retry.is_none() => {}
          _ = tokio::time::sleep(RETRY_INTERVAL), if self.retry.is_some() => {}
        }
      }
      let outcome = self.update(worker).await?;
      // An exit after an `await` looks like an error of the new code.
      if worker
        .js_runtime()
        .op_state()
        .borrow()
        .has::<WatcherExited>()
      {
        return Err(CoreErrorKind::ExecutionTerminated.into_box());
      }
      match outcome {
        Outcome::Continue => {}
        Outcome::Restart(reason) => {
          self.is_restarting = true;
          self.watcher.print(format!("Restart needed: {reason}"));
          let result = tokio::time::timeout(
            FULL_RELOAD_TIMEOUT,
            worker.js_runtime().dispatch_hot_full_reload(),
          )
          .await;
          return result.unwrap_or(Ok(()));
        }
      }
    }
  }

  /// Follows the documentation of `JsRuntime::apply_hot_update`.
  async fn update(
    &mut self,
    worker: &mut LibMainWorker,
  ) -> Result<Outcome, CoreError> {
    self.changes.receive_pending();
    let mut changed = vec![];
    if !self.changes.is_empty() {
      match self.changed_modules(worker) {
        Ok(modules) => changed = modules,
        Err(reason) => return Ok(Outcome::Restart(reason)),
      }
    }
    self.unapplied.extend(changed.iter().cloned());

    let has_files =
      !changed.is_empty() || self.retry.as_ref().is_some_and(|r| r.has_files);
    let mut graph_update = None;
    if has_files {
      // This may have to wait for an `import()` of the program.
      let update = self.graph.update(
        &self.unapplied,
        &self.entry_points,
        &self.permissions,
      );
      match run_event_loop_until(worker, update).await? {
        Ok(update) => graph_update = Some(update),
        Err(error) => return Ok(Outcome::Restart(error.to_string())),
      }
    }

    let result = select! {
      biased;
      result = worker.js_runtime().apply_hot_update(&changed) => result?,
      _ = async {
        self.changes.wait().await;
        tokio::time::sleep(UPDATE_TIMEOUT).await;
      } => {
        return Ok(Outcome::Restart(
          "files changed again while an update was still running".to_string(),
        ));
      }
    };
    match result {
      HotUpdate::Updated(modules) => {
        self.retry = None;
        if let Some(update) = graph_update {
          // At least one module runs again unless the new code failed, which
          // the program has reported.
          if modules.is_empty() {
            self.undo(update);
          } else {
            self.unapplied.clear();
            self.awaited.clear();
          }
        }
        for module in modules {
          dispatch_hmr_event(worker, &module)?;
          self
            .watcher
            .print(format!("Replaced changed module {module}"));
        }
        Ok(Outcome::Continue)
      }
      HotUpdate::Retry { reason } => {
        if let Some(update) = graph_update {
          self.undo(update);
        }
        let count = self.retry.as_ref().map_or(0, |retry| retry.count) + 1;
        if count > MAX_RETRIES {
          return Ok(Outcome::Restart(reason));
        }
        self.retry = Some(Retry { count, has_files });
        Ok(Outcome::Continue)
      }
      HotUpdate::Restart { reason } => Ok(Outcome::Restart(reason)),
    }
  }

  fn undo(&mut self, update: HotGraphUpdate) {
    self.awaited = update.added();
    self.graph.undo(update);
  }

  /// The modules to update for the paths in `changes`, or why the program needs
  /// to be restarted.
  fn changed_modules(
    &mut self,
    worker: &mut LibMainWorker,
  ) -> Result<Vec<ModuleSpecifier>, String> {
    let Some(paths) = self.changes.take() else {
      return Err("a watched file was removed".to_string());
    };
    let used_elsewhere = self.graph.used_elsewhere();
    // The watcher doesn't tell which files are gone.
    let files = self.graph.files();
    if let Some(path) = files
      .iter()
      .chain(&used_elsewhere)
      .filter_map(|s| deno_path_util::url_to_file_path(s).ok())
      .chain(self.other_paths.iter().cloned())
      .find(|path| !path.exists())
    {
      return Err(format!("{} was removed", path.display()));
    }
    let modules: Vec<_> = worker
      .js_runtime()
      .loaded_module_specifiers()
      .into_iter()
      .filter(|specifier| self.graph.is_code(specifier))
      .chain(self.awaited.iter().cloned())
      .collect();
    modules_at_paths(&paths, &modules, &used_elsewhere)
  }
}

/// Finds the modules to update for changed `paths`, which are canonical like
/// the watcher's. A file can be several modules: through symlinks, or with
/// different queries. Fails if there is a path that isn't one of `modules`, or
/// that is also `used_elsewhere`.
fn modules_at_paths(
  paths: &BTreeSet<PathBuf>,
  modules: &[ModuleSpecifier],
  used_elsewhere: &[ModuleSpecifier],
) -> Result<Vec<ModuleSpecifier>, String> {
  let modules = by_canonical_path(modules);
  let used_elsewhere = by_canonical_path(used_elsewhere);
  let mut found = vec![];
  for path in paths {
    if used_elsewhere.contains_key(path) {
      return Err(format!("{} is used by a worker or as data", path.display()));
    }
    let Some(specifiers) = modules.get(path) else {
      return Err(format!("{} isn't a loaded module", path.display()));
    };
    found.extend(specifiers.iter().map(|specifier| (*specifier).clone()));
  }
  Ok(found)
}

fn by_canonical_path(
  specifiers: &[ModuleSpecifier],
) -> HashMap<PathBuf, Vec<&ModuleSpecifier>> {
  let canonical_path = |specifier: &ModuleSpecifier| {
    let path = deno_path_util::url_to_file_path(specifier).ok()?;
    canonicalize_path(Path::new(&path)).ok()
  };
  let mut by_path: HashMap<PathBuf, Vec<&ModuleSpecifier>> = HashMap::new();
  for specifier in specifiers {
    if let Some(path) = canonical_path(specifier) {
      by_path.entry(path).or_default().push(specifier);
    }
  }
  by_path
}

/// Runs the event loop only as long as the program has something to do.
async fn run_event_loop_until<T>(
  worker: &mut LibMainWorker,
  future: impl Future<Output = T>,
) -> Result<T, CoreError> {
  let mut future = pin!(future);
  select! {
    biased;
    output = &mut future => return Ok(output),
    result = worker.run_event_loop(false) => result?,
  }
  Ok(future.await)
}

fn dispatch_hmr_event(
  worker: &mut LibMainWorker,
  module: &ModuleSpecifier,
) -> Result<(), CoreError> {
  let path = serde_json::Value::from(module.as_str());
  worker.js_runtime().execute_script(
    "[ende:hmr]",
    format!(
      "dispatchEvent(new CustomEvent(\"hmr\", {{ detail: {{ path: {path} }} }}));"
    ),
  )?;
  Ok(())
}

/// The changes that the watcher reported and that aren't dealt with yet.
struct Changes {
  receiver: broadcast::Receiver<Option<Vec<PathBuf>>>,
  paths: BTreeSet<PathBuf>,
  /// Whether something changed that the watcher has no path for, which is so
  /// for removed files.
  has_unknown: bool,
}

impl Changes {
  fn new(receiver: broadcast::Receiver<Option<Vec<PathBuf>>>) -> Self {
    Self {
      receiver,
      paths: Default::default(),
      has_unknown: false,
    }
  }

  /// Waits for more changes. Nothing is lost if the future is dropped.
  async fn wait(&mut self) {
    match self.receiver.recv().await {
      Ok(paths) => self.add(paths),
      // Too many changes to remember. There is always a sender.
      Err(_) => self.has_unknown = true,
    }
  }

  fn receive_pending(&mut self) {
    loop {
      match self.receiver.try_recv() {
        Ok(paths) => self.add(paths),
        Err(broadcast::error::TryRecvError::Lagged(_)) => {
          self.has_unknown = true;
        }
        Err(_) => break,
      }
    }
  }

  fn add(&mut self, paths: Option<Vec<PathBuf>>) {
    match paths {
      Some(paths) if !paths.is_empty() => self.paths.extend(paths),
      _ => self.has_unknown = true,
    }
  }

  fn is_empty(&self) -> bool {
    self.paths.is_empty() && !self.has_unknown
  }

  /// Returns nothing if there are unknown changes.
  fn take(&mut self) -> Option<BTreeSet<PathBuf>> {
    let paths = std::mem::take(&mut self.paths);
    (!std::mem::take(&mut self.has_unknown)).then_some(paths)
  }
}

#[cfg(test)]
mod tests;
