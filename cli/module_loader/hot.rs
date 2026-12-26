// Copyright 2026 the Ende authors. MIT license.

//! The module graph during hot module replacement. The loader takes all code
//! from the graph, so updating the graph is what gives reloaded modules their
//! new code, and their source maps with it. (Ende only.)

use std::collections::BTreeSet;
use std::collections::HashSet;
use std::sync::Arc;

use deno_error::JsErrorBox;
use deno_graph::GraphKind;
use deno_graph::ModuleGraph;
use deno_graph::WalkOptions;
use ende_core::ModuleSpecifier;
use ende_runtime::ende_permissions::PermissionsContainer;

use super::SharedCliModuleLoaderState;
use crate::graph_container::ModuleGraphContainer;
use crate::graph_container::ModuleGraphUpdatePermit;

/// The graph of the main thread's modules.
#[derive(Clone)]
pub struct HotGraph {
  shared: Arc<SharedCliModuleLoaderState>,
}

/// An update of the graph that can be undone, so that the graph stays the one
/// of the running code if the program refuses the new code.
pub struct HotGraphUpdate {
  before: Arc<ModuleGraph>,
  after: Arc<ModuleGraph>,
}

impl HotGraphUpdate {
  /// The local modules that weren't in the graph before.
  pub fn added(&self) -> Vec<ModuleSpecifier> {
    self
      .after
      .specifiers()
      .map(|(specifier, _)| specifier)
      .filter(|s| s.scheme() == "file" && !is_in_graph(&self.before, s))
      .cloned()
      .collect()
  }
}

impl HotGraph {
  pub(super) fn new(shared: Arc<SharedCliModuleLoaderState>) -> Self {
    Self { shared }
  }

  /// Whether `specifier` is JavaScript or TypeScript code, maybe with an error
  /// that an update left in the graph.
  pub fn is_code(&self, specifier: &ModuleSpecifier) -> bool {
    let graph = self.shared.main_module_graph_container.graph();
    matches!(
      graph.try_get(specifier),
      Ok(Some(deno_graph::Module::Js(_))) | Err(_)
    )
  }

  /// The local files that are in use other than as a module of the main thread:
  /// in workers, which can't replace modules, or as data.
  pub fn used_elsewhere(&self) -> Vec<ModuleSpecifier> {
    let used_elsewhere = self.shared.used_elsewhere.as_ref();
    used_elsewhere
      .map(|files| files.lock().iter().cloned().collect())
      .unwrap_or_default()
  }

  /// The local files in the graph, loaded or not.
  pub fn files(&self) -> Vec<ModuleSpecifier> {
    let graph = self.shared.main_module_graph_container.graph();
    graph
      .modules()
      .map(|module| module.specifier())
      .filter(|specifier| specifier.scheme() == "file")
      .cloned()
      .collect()
  }

  /// Reads the `changed` files again, and whatever they import that isn't in
  /// the graph yet. A file that can't be loaded isn't an error here: loading
  /// the module will report it.
  ///
  /// Imports are subject to the same checks as when the program is started.
  /// What the `entry_points` import, directly or not, is checked as static
  /// imports. Everything else is only in the graph because of an `import()` of
  /// a computed specifier, so what it imports is checked like one.
  pub async fn update(
    &self,
    changed: &BTreeSet<ModuleSpecifier>,
    entry_points: &[ModuleSpecifier],
    permissions: &PermissionsContainer,
  ) -> Result<HotGraphUpdate, JsErrorBox> {
    let container = &self.shared.main_module_graph_container;
    let mut permit = container.acquire_update_permit().await;
    let before = container.graph();
    let graph = permit.graph_mut();

    // An update can make more of the changed files reachable.
    let mut left = changed.clone();
    let mut reloaded = BTreeSet::new();
    loop {
      let reachable = self.reachable(graph, entry_points);
      let next: BTreeSet<_> = left
        .iter()
        .filter(|specifier| reachable.contains(*specifier))
        .cloned()
        .collect();
      if next.is_empty() {
        break;
      }
      left.retain(|specifier| !next.contains(specifier));
      self
        .reload(
          graph,
          &next,
          /* is dynamic */ false,
          entry_points,
          permissions,
        )
        .await?;
      reloaded.extend(next);
    }
    // The imports of a file that isn't reachable any more got the wrong checks.
    // If there is an error, nothing beyond it is reachable, and the update is
    // going to be undone.
    let has_error = reloaded.iter().any(|s| graph.try_get(s).is_err());
    if !has_error {
      let reachable = self.reachable(graph, entry_points);
      if let Some(specifier) = reloaded
        .iter()
        .find(|specifier| !reachable.contains(*specifier))
      {
        return Err(JsErrorBox::generic(format!(
          "{specifier} changed and isn't imported any more"
        )));
      }
    }
    left.retain(|specifier| is_in_graph(graph, specifier));
    if !left.is_empty() {
      self
        .reload(graph, &left, /* is dynamic */ true, &[], permissions)
        .await?;
    }
    graph.prune_types();

    // What `prepare_load` checks when the program is started.
    if let Some(sandboxes) = &self.shared.sandboxes {
      sandboxes.check_unambiguous(graph)?;
      sandboxes.check_write_grants_against_graph(graph)?;
    }
    if let Some(checks) = &self.shared.pin_checks {
      checks.check(graph)?;
    }

    permit.commit();
    Ok(HotGraphUpdate {
      before,
      after: container.graph(),
    })
  }

  /// Brings the old code back, unless other modules were loaded since. Keeping
  /// the new code then only affects the positions in stack traces.
  pub fn undo(&self, update: HotGraphUpdate) {
    self
      .shared
      .main_module_graph_container
      .undo_update(&update.after, update.before);
  }

  async fn reload(
    &self,
    graph: &mut ModuleGraph,
    specifiers: &BTreeSet<ModuleSpecifier>,
    is_dynamic: bool,
    entry_points: &[ModuleSpecifier],
    permissions: &PermissionsContainer,
  ) -> Result<(), JsErrorBox> {
    self
      .shared
      .module_load_preparer
      .reload_specifiers(
        graph,
        specifiers.iter().cloned().collect(),
        is_dynamic,
        permissions.clone(),
        Some((self.shared.project_folder.clone(), entry_points.to_vec())),
      )
      .await
      .map_err(JsErrorBox::from_err)
  }

  /// The modules whose imports are checked as static ones when the program is
  /// started, including the ones behind an `import()` of a literal specifier.
  fn reachable(
    &self,
    graph: &ModuleGraph,
    entry_points: &[ModuleSpecifier],
  ) -> HashSet<ModuleSpecifier> {
    let options = &self.shared.module_load_preparer.options;
    graph
      .walk(
        entry_points.iter(),
        WalkOptions {
          check_js: deno_graph::CheckJsOption::False,
          follow_dynamic: !options.unstable_lazy_dynamic_imports(),
          kind: GraphKind::CodeOnly,
          prefer_fast_check_graph: false,
        },
      )
      .map(|(specifier, _)| specifier.clone())
      .collect()
  }
}

/// Whether the graph has the module, or the error of loading it.
fn is_in_graph(graph: &ModuleGraph, specifier: &ModuleSpecifier) -> bool {
  !matches!(graph.try_get(specifier), Ok(None))
}
