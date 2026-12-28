// Copyright 2026 the Ende authors. MIT license.

//! `import.meta.hot`: which modules to run again when files change, and when
//! to call what modules registered. The other half is `hot.js`. It behaves
//! like Vite's (`propagateUpdate` and `updateModules` on its server, and the
//! client's `HMRClient`), except where a comment says otherwise. (Ende only.)

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::rc::Rc;
use std::task::Poll;

use futures::FutureExt;
use futures::task::AtomicWaker;
use serde::Deserialize;
use serde::Serialize;

use super::ModuleMap;
use super::ModuleMapData;
use super::script_origin;
use crate::JsRuntime;
use crate::ModuleSpecifier;
use crate::error::CoreError;
use crate::error::CoreErrorKind;
use crate::modules::ModuleConcreteError;
use crate::modules::ModuleId;
use crate::modules::RequestedModuleType;
use crate::modules::ResolutionKind;
use crate::runtime::JsRealm;

/// What came of [`JsRuntime::apply_hot_update`]. (Ende only.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotUpdate {
  /// There is nothing left to do. Lists the modules that were run again: none
  /// if the new code failed, which the app's console was told, or if no loaded
  /// module changed.
  Updated(Vec<ModuleSpecifier>),
  /// The changes can't be applied to the running program. Until it is
  /// restarted, further updates have the same result.
  Restart { reason: String },
  /// Not now, because of something that is still loading or being evaluated.
  /// The changes are remembered.
  Retry { reason: String },
}

/// The state of `import.meta.hot` that isn't in `hot.js`.
#[derive(Default)]
pub(super) struct HotState {
  /// What `hot.js` returned. Set when a module first uses `import.meta`.
  hooks: RefCell<Option<v8::Global<v8::Object>>>,
  updates: RefCell<HotUpdates>,
  invalidations: Rc<Invalidations>,
}

impl HotState {
  pub(super) fn destroy(&self) {
    self.hooks.borrow_mut().take();
  }
}

#[derive(Default)]
struct HotUpdates {
  /// Changed modules that aren't dealt with yet.
  changed: BTreeSet<ModuleSpecifier>,
  /// Changed modules whose new code failed, so the old code still runs. They
  /// are part of the next update too: the fix may be in a file that isn't
  /// loaded because of the failure.
  failed: BTreeSet<ModuleSpecifier>,
  /// Modules that were updated and haven't been invalidated since. Only those
  /// can be, as in Vite.
  can_be_invalidated: HashSet<ModuleSpecifier>,
  /// Modules invalidated since a file last changed.
  invalidated: HashSet<ModuleSpecifier>,
  /// Modules that ran again since [`HotUpdate::Updated`] was last returned.
  updated: BTreeSet<ModuleSpecifier>,
  /// Modules that nothing imports any more, but that couldn't be evicted yet.
  unused: BTreeSet<ModuleSpecifier>,
}

/// Calls of `hot.invalidate()` that aren't dealt with yet.
#[derive(Default)]
struct Invalidations {
  queue: RefCell<VecDeque<Invalidation>>,
  waker: AtomicWaker,
}

struct Invalidation {
  path: ModuleSpecifier,
  first_invalidated_by: String,
  message: String,
}

/// What a module accepts, from `hot.js`.
#[derive(Deserialize)]
struct Accepted {
  id: ModuleId,
  path: String,
  #[serde(rename = "self")]
  itself: bool,
  deps: Vec<String>,
  /// Not set unless the module called `acceptExports()`.
  exports: Option<Vec<String>>,
}

/// A module that accepts an update, and of which module: itself or one that it
/// imports.
struct Boundary {
  id: ModuleId,
  path: ModuleSpecifier,
  accepted: ModuleSpecifier,
  /// From the changed module to the boundary, each imported by the next.
  chain: Vec<ModuleSpecifier>,
}

struct Update {
  /// The changed modules, or the importers of an invalidated one.
  starts: BTreeSet<ModuleSpecifier>,
  /// The modules to run again: the changed ones, and those that import them up
  /// to the boundaries.
  specifiers: Vec<ModuleSpecifier>,
  boundaries: Vec<Boundary>,
  invalidation: Option<Invalidation>,
}

enum Next {
  Nothing,
  Update(Update),
  Restart(String),
}

/// Finds the boundaries of an update.
struct Propagation<'a> {
  data: &'a ModuleMapData,
  accepted: &'a HashMap<String, Accepted>,
  /// The modules to run again, with their importers unless they accept
  /// themselves.
  traversed: BTreeMap<ModuleSpecifier, Vec<ModuleSpecifier>>,
  boundaries: Vec<Boundary>,
}

impl Propagation<'_> {
  /// Returns whether an importer was reached that nothing imports and that
  /// doesn't accept the update.
  fn propagate(&mut self, chain: &[ModuleSpecifier]) -> bool {
    let module = chain.last().unwrap();
    if self.traversed.contains_key(module) {
      return false;
    }
    self.traversed.insert(module.clone(), vec![]);
    let accepted = self.accepted.get(module.as_str());
    if let Some(accepted) = accepted
      && accepted.itself
    {
      self.add_boundary(accepted, module, chain.to_vec());
      return false;
    }
    let importers = self.data.direct_importers(module);
    self.traversed.insert(module.clone(), importers.clone());
    // V8 doesn't tell which names an importer uses, so all importers have to
    // accept the update as well. Vite does the same, unless its experimental
    // `hmrPartialAccept` is on.
    if let Some(accepted) = accepted
      && accepted.exports.is_some()
    {
      self.add_boundary(accepted, module, chain.to_vec());
    } else if importers.is_empty() {
      return true;
    }
    for importer in importers {
      let mut chain = chain.to_vec();
      chain.push(importer.clone());
      if let Some(accepted) = self.accepted.get(importer.as_str())
        && accepted.deps.iter().any(|dep| dep == module.as_str())
      {
        self.add_boundary(accepted, module, chain);
      } else if !chain[..chain.len() - 1].contains(&importer)
        && self.propagate(&chain)
      {
        return true;
      }
    }
    false
  }

  /// A module that would be evicted but not run again, because no boundary
  /// imports it: it is part of a cycle that nothing else imports, like a main
  /// module that is imported by what it imports. Vite ignores the change then,
  /// which would leave the program with old code.
  fn unreachable(&self) -> Option<&ModuleSpecifier> {
    let accepted: BTreeSet<_> =
      self.boundaries.iter().map(|b| &b.accepted).collect();
    let mut left: BTreeSet<_> = self
      .traversed
      .keys()
      .filter(|m| !accepted.contains(m))
      .collect();
    loop {
      let unreachable: BTreeSet<_> = left
        .iter()
        .copied()
        .filter(|module| {
          self.traversed[*module].iter().all(|importer| {
            left.contains(importer) || !self.traversed.contains_key(importer)
          })
        })
        .collect();
      if unreachable.len() == left.len() {
        break;
      }
      left = unreachable;
    }
    left.pop_first()
  }

  fn add_boundary(
    &mut self,
    boundary: &Accepted,
    accepted: &ModuleSpecifier,
    chain: Vec<ModuleSpecifier>,
  ) {
    self.boundaries.push(Boundary {
      id: boundary.id,
      path: chain.last().unwrap().clone(),
      accepted: accepted.clone(),
      chain,
    });
  }
}

/// Whether a boundary is part of an import cycle with what it accepts. The
/// modules may then depend on the order they first ran in, which a reload that
/// starts at the boundary changes.
fn is_within_circular_import(
  data: &ModuleMapData,
  boundary: &Boundary,
) -> bool {
  let mut seen = HashSet::from([boundary.path.clone()]);
  let mut stack = vec![boundary.path.clone()];
  while let Some(module) = stack.pop() {
    for importer in data.direct_importers(&module) {
      if boundary.chain.contains(&importer) {
        return true;
      }
      if seen.insert(importer.clone()) {
        stack.push(importer);
      }
    }
  }
  false
}

fn function<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  callback: impl v8::MapFnTo<v8::FunctionCallback>,
) -> v8::Local<'s, v8::Value> {
  v8::Function::new(scope, callback).unwrap().into()
}

/// The functions `hot.js` calls. They aren't ops, because those can be reached
/// through `Ende[Ende.internal]`.
fn natives<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
  let entries = [
    ("canonicalName", function(scope, canonical_name)),
    ("invalidate", function(scope, invalidate)),
    ("isCurrent", function(scope, is_current)),
    ("resolve", function(scope, resolve)),
  ];
  let natives = v8::Object::new(scope);
  for (name, function) in entries {
    let name = v8::String::new(scope, name).unwrap();
    natives.create_data_property(scope, name.into(), function);
  }
  natives
}

/// `canonicalName(specifier)`: the name after redirects.
fn canonical_name(
  scope: &mut v8::PinScope,
  args: v8::FunctionCallbackArguments,
  mut rv: v8::ReturnValue,
) {
  let specifier = args.get(0).to_rust_string_lossy(scope);
  let module_map = JsRealm::module_map_from(scope);
  let data = module_map.get_data().borrow();
  let name = data.canonical_name(&specifier);
  rv.set(v8::String::new(scope, name).unwrap().into());
}

/// `isCurrent(id)`: see [`ModuleMapData::is_current`].
fn is_current(
  scope: &mut v8::PinScope,
  args: v8::FunctionCallbackArguments,
  mut rv: v8::ReturnValue,
) {
  let id = args.get(0).integer_value(scope).unwrap() as ModuleId;
  let module_map = JsRealm::module_map_from(scope);
  rv.set_bool(module_map.get_data().borrow().is_current(id));
}

/// `resolve(specifier, referrer)`: as an import statement does it.
fn resolve(
  scope: &mut v8::PinScope,
  args: v8::FunctionCallbackArguments,
  mut rv: v8::ReturnValue,
) {
  let specifier = args.get(0).to_rust_string_lossy(scope);
  let referrer = args.get(1).to_rust_string_lossy(scope);
  let module_map = JsRealm::module_map_from(scope);
  match module_map.resolve_with_scope(
    scope,
    &specifier,
    &referrer,
    ResolutionKind::Import,
    &HashMap::new(),
  ) {
    Ok(resolved) => {
      rv.set(v8::String::new(scope, resolved.as_str()).unwrap().into())
    }
    Err(error) => crate::error::throw_js_error_class(scope, &error),
  }
}

/// `invalidate(path, firstInvalidatedBy, message)`
fn invalidate(
  scope: &mut v8::PinScope,
  args: v8::FunctionCallbackArguments,
  _rv: v8::ReturnValue,
) {
  let path = args.get(0).to_rust_string_lossy(scope);
  let invalidation = Invalidation {
    path: ModuleSpecifier::parse(&path).unwrap(),
    first_invalidated_by: args.get(1).to_rust_string_lossy(scope),
    message: args.get(2).to_rust_string_lossy(scope),
  };
  let module_map = JsRealm::module_map_from(scope);
  let invalidations = &module_map.hot.invalidations;
  invalidations.queue.borrow_mut().push_back(invalidation);
  invalidations.waker.wake();
}

impl ModuleMap {
  /// The value of `import.meta.hot` for a module, if it gets one.
  pub(crate) fn create_hot_context<'s>(
    &self,
    scope: &mut v8::PinScope<'s, '_>,
    module: &v8::Global<v8::Module>,
    name: &str,
  ) -> Option<v8::Local<'s, v8::Value>> {
    if !self.hmr_enabled || !name.starts_with("file:") {
      return None;
    }
    let id = self.get_data().borrow().get_info_by_module(module)?.id;
    let args = [to_v8(scope, id), to_v8(scope, name)];
    self.call_hot_hook(scope, "createContext", &args)
  }

  /// Calls a function of `hot.js`. They don't throw, so there is only no
  /// result if the execution was terminated.
  fn call_hot_hook<'s>(
    &self,
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
  ) -> Option<v8::Local<'s, v8::Value>> {
    let hooks = self.hot.hooks.borrow().clone();
    let hooks = match hooks {
      Some(hooks) => v8::Local::new(scope, hooks),
      None => {
        let name =
          v8::String::new_external_onebyte_static(scope, b"ext:core/hot.js")?;
        let origin = script_origin(scope, name, false, None);
        let source =
          v8::String::new(scope, include_str!("../../hot.js")).unwrap();
        let script = v8::Script::compile(scope, source, Some(&origin))?;
        let init: v8::Local<v8::Function> =
          script.run(scope)?.try_into().unwrap();
        let bootstrap = self.get_data().borrow().captured_bootstrap.clone();
        let bootstrap = bootstrap.into_inner().unwrap();
        let bootstrap = v8::Local::new(scope, bootstrap);
        let natives = natives(scope).into();
        let undefined = v8::undefined(scope).into();
        let hooks: v8::Local<v8::Object> = init
          .call(scope, undefined, &[bootstrap, natives])?
          .try_into()
          .unwrap();
        *self.hot.hooks.borrow_mut() = Some(v8::Global::new(scope, hooks));
        hooks
      }
    };
    let name = v8::String::new(scope, name).unwrap();
    let hook: v8::Local<v8::Function> =
      hooks.get(scope, name.into())?.try_into().unwrap();
    let undefined = v8::undefined(scope).into();
    hook.call(scope, undefined, args)
  }

  /// Remember that the module whose code is calling `import()` imports
  /// `specifier`.
  pub(super) fn record_dynamic_import(
    &self,
    scope: &mut v8::PinScope,
    referrer: &str,
    specifier: &ModuleSpecifier,
  ) {
    // V8 only tells the name of the importer. It may be a copy that a reload
    // replaced, whose imports don't count. Copies that share a script have the
    // same imports.
    let Some(script_id) = v8::StackTrace::current_stack_trace(scope, 1)
      .and_then(|stack| stack.get_frame(scope, 0))
      .map(|frame| frame.get_script_id() as i32)
    else {
      return;
    };
    let mut data = self.data.borrow_mut();
    let importers: Vec<_> = data
      .info
      .iter()
      .filter(|info| info.name.as_str() == referrer)
      .map(|info| info.id)
      .filter(|id| {
        v8::Local::new(scope, &data.handles[*id]).script_id() == Some(script_id)
      })
      .collect();
    for id in importers {
      data
        .dynamic_requests
        .entry(id)
        .or_default()
        .insert(specifier.clone());
    }
  }

  /// The id of a JavaScript module.
  fn js_module_id(&self, specifier: &ModuleSpecifier) -> Option<ModuleId> {
    self.get_id(specifier.as_str(), RequestedModuleType::None)
  }

  /// What the modules accept, by path.
  fn accepted_updates(
    &self,
    scope: &mut v8::PinScope,
  ) -> HashMap<String, Accepted> {
    if self.hot.hooks.borrow().is_none() {
      return HashMap::new();
    }
    let Some(accepted) = self.call_hot_hook(scope, "accepted", &[]) else {
      return HashMap::new();
    };
    let mut accepted: Vec<Accepted> =
      serde_v8::from_v8(scope, accepted).unwrap();
    for module in &mut accepted {
      // Accepting all exports is the same as accepting the module.
      if !module.itself
        && let Some(accepted) = &module.exports
      {
        let exports = self.export_names(scope, module.id);
        module.itself = exports.iter().all(|e| accepted.contains(e));
      }
    }
    accepted.into_iter().map(|a| (a.path.clone(), a)).collect()
  }

  fn export_names(
    &self,
    scope: &mut v8::PinScope,
    id: ModuleId,
  ) -> Vec<String> {
    let module = self.get_module(scope, id).unwrap();
    let namespace: v8::Local<v8::Object> =
      module.get_module_namespace().try_into().unwrap();
    // Asking for enumerable properties only, the default, reads the exports,
    // which throws for those that have no value yet.
    let args = v8::GetPropertyNamesArgsBuilder::new()
      .property_filter(
        v8::PropertyFilter::ALL_PROPERTIES | v8::PropertyFilter::SKIP_SYMBOLS,
      )
      .build();
    let names = namespace.get_own_property_names(scope, args).unwrap();
    serde_v8::from_v8(scope, names.into()).unwrap()
  }

  fn next_update(&self, scope: &mut v8::PinScope) -> Next {
    let accepted = self.accepted_updates(scope);
    let data = self.get_data().borrow();
    let mut updates = self.hot.updates.borrow_mut();

    let loaded: HashSet<_> =
      data.loaded_module_specifiers().into_iter().collect();
    let mut starts: BTreeSet<_> = updates
      .changed
      .iter()
      .map(|specifier| data.canonical_specifier(specifier))
      .filter(|specifier| loaded.contains(specifier))
      .collect();
    let mut invalidation = None;
    if starts.is_empty() {
      updates.changed.clear();
      loop {
        let Some(next) = self.hot.invalidations.queue.borrow_mut().pop_front()
        else {
          return Next::Nothing;
        };
        // The same conditions as in Vite.
        if updates.can_be_invalidated.contains(&next.path)
          && accepted
            .get(next.path.as_str())
            .is_some_and(|accepted| accepted.itself)
        {
          starts.extend(data.direct_importers(&next.path));
          updates.invalidated.insert(next.path.clone());
          invalidation = Some(next);
          break;
        }
      }
    }

    let mut propagation = Propagation {
      data: &data,
      accepted: &accepted,
      traversed: Default::default(),
      boundaries: vec![],
    };
    if let Some(invalidation) = &invalidation {
      let invalidated = |reason: &str| {
        let message = &invalidation.message;
        let separator = if message.is_empty() { "" } else { ": " };
        Next::Restart(format!(
          "{} was invalidated{separator}{message} ({reason})",
          invalidation.path
        ))
      };
      if starts.is_empty() {
        return invalidated("nothing imports it");
      }
      for start in &starts {
        if propagation.propagate(std::slice::from_ref(start)) {
          return invalidated("no importer accepts the update");
        }
      }
      // Vite only looks for the first module that was invalidated. Looking for
      // all of them ends any chain of invalidations, because each step needs a
      // module that wasn't invalidated yet.
      if propagation
        .boundaries
        .iter()
        .any(|boundary| updates.invalidated.contains(&boundary.accepted))
      {
        return invalidated("circular import");
      }
    } else {
      for start in &starts {
        if propagation.propagate(std::slice::from_ref(start)) {
          return Next::Restart(format!(
            "no module accepts updates of {start}"
          ));
        }
      }
    }
    if let Some(module) = propagation.unreachable() {
      return Next::Restart(format!("no module accepts updates of {module}"));
    }
    Next::Update(Update {
      starts,
      specifiers: propagation.traversed.into_keys().collect(),
      boundaries: propagation.boundaries,
      invalidation,
    })
  }
}

/// Whether this is an `Ende.errors.AddrInUse`.
fn is_address_in_use(error: &CoreError) -> bool {
  matches!(
    error.as_kind(),
    CoreErrorKind::Js(error) if error.name.as_deref() == Some("AddrInUse")
  )
}

fn to_v8<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  value: impl Serialize,
) -> v8::Local<'s, v8::Value> {
  serde_v8::to_v8(scope, value).unwrap()
}

/// `import.meta.hot`. (Ende only.)
impl JsRuntime {
  /// Tells the program that files changed, by running the modules that depend
  /// on them again as far as `import.meta.hot` allows. Behaves like Vite.
  /// Requires [`RuntimeOptions::hmr`].
  ///
  /// How a caller uses this and the two methods below, besides running the
  /// event loop:
  ///
  /// 1. Take the future of [`Self::hot_invalidated`].
  /// 2. Run the event loop until files change or that future resolves. Stop
  ///    running it, and call this method with all the files that changed
  ///    together, or with none in the second case. It runs the event loop
  ///    itself while it waits for the program.
  /// 3. Look at the result:
  ///    - [`HotUpdate::Updated`]: go to 1.
  ///    - [`HotUpdate::Retry`]: do the same after a short while, passing only
  ///      what changed since, if anything. Restart if it keeps happening.
  ///    - [`HotUpdate::Restart`] means restart.
  ///    - An error: the program failed, as if running the event loop had
  ///      returned the error.
  /// 4. Before any restart, whatever the reason, call
  ///    [`Self::dispatch_hot_full_reload`].
  ///
  /// The module loader must return the new code. Changed files that aren't
  /// loaded as modules are ignored; compare with
  /// [`Self::loaded_module_specifiers`] to treat them differently.
  ///
  /// All files are one update, which either applies as a whole or not at all.
  /// If the new code fails, the old modules stay in use, and the files are
  /// tried again the next time any file changes. So they are if the future is
  /// dropped before it has finished.
  ///
  /// [`RuntimeOptions::hmr`]: crate::RuntimeOptions::hmr
  pub async fn apply_hot_update(
    &mut self,
    changed: &[ModuleSpecifier],
  ) -> Result<HotUpdate, CoreError> {
    let module_map = self.module_map();
    if !module_map.hmr_enabled {
      return Ok(HotUpdate::Restart {
        reason: "hot module replacement is not enabled".to_string(),
      });
    }
    if !changed.is_empty() {
      let mut updates = module_map.hot.updates.borrow_mut();
      let failed = std::mem::take(&mut updates.failed);
      updates.changed.extend(failed);
      updates.changed.extend(changed.iter().cloned());
      updates.invalidated.clear();
    }
    loop {
      let next = {
        crate::scope!(scope, self);
        module_map.next_update(scope)
      };
      match next {
        Next::Nothing => {
          let updated =
            std::mem::take(&mut module_map.hot.updates.borrow_mut().updated);
          return Ok(HotUpdate::Updated(updated.into_iter().collect()));
        }
        Next::Restart(reason) => return Ok(HotUpdate::Restart { reason }),
        Next::Update(update) => {
          if let Some(stopped) = self.run_hot_update(update).await? {
            return Ok(stopped);
          }
        }
      }
    }
  }

  /// Resolves when a module called `import.meta.hot.invalidate()`, for which
  /// [`Self::apply_hot_update`] must be called.
  pub fn hot_invalidated(&self) -> impl Future<Output = ()> + 'static {
    let invalidations = self.module_map().hot.invalidations.clone();
    poll_fn(move |cx| {
      invalidations.waker.register(cx.waker());
      if invalidations.queue.borrow().is_empty() {
        Poll::Pending
      } else {
        Poll::Ready(())
      }
    })
  }

  /// Lets the program know that it is about to be restarted, with the
  /// `vite:beforeFullReload` event.
  pub async fn dispatch_hot_full_reload(&mut self) -> Result<(), CoreError> {
    self
      .notify_hot(
        "vite:beforeFullReload",
        serde_json::json!({ "type": "full-reload", "path": "*" }),
      )
      .await
  }

  /// Returns something if the caller has to act before anything else is done.
  async fn run_hot_update(
    &mut self,
    update: Update,
  ) -> Result<Option<HotUpdate>, CoreError> {
    let module_map = self.module_map();
    let Update {
      starts,
      specifiers,
      boundaries,
      invalidation,
    } = update;
    let mut roots: Vec<ModuleSpecifier> = vec![];
    for boundary in &boundaries {
      if !roots.contains(&boundary.accepted) {
        roots.push(boundary.accepted.clone());
      }
    }
    let old_ids: Vec<(ModuleSpecifier, ModuleId)> = specifiers
      .iter()
      .filter_map(|s| Some((s.clone(), module_map.js_module_id(s)?)))
      .collect();
    // Load and link first. The program can't tell, and only what is left to
    // fail then, the evaluation, fails after the disposers have run. Vite runs
    // them before it knows whether the new code even parses.
    let prepared = match self.prepare_reload(&specifiers, &roots).await {
      Err(error) => match error.as_kind() {
        CoreErrorKind::Module(ModuleConcreteError::ReloadRefused(refusal)) => {
          let reason = refusal.reason.clone();
          if !refusal.is_temporary {
            return Ok(Some(HotUpdate::Restart { reason }));
          }
          if let Some(invalidation) = invalidation {
            let queue = &module_map.hot.invalidations.queue;
            queue.borrow_mut().push_front(invalidation);
          }
          return Ok(Some(HotUpdate::Retry { reason }));
        }
        _ => Err(error),
      },
      prepared => prepared,
    };

    {
      let mut updates = module_map.hot.updates.borrow_mut();
      if let Some(invalidation) = &invalidation {
        updates.can_be_invalidated.remove(&invalidation.path);
      }
      updates
        .can_be_invalidated
        .extend(specifiers.iter().cloned());
    }
    let calls: Vec<_> = boundaries
      .iter()
      .map(|b| (b.id, b.path.as_str(), b.accepted.as_str()))
      .collect();
    let dispose_ids: Vec<ModuleId> = match prepared {
      Ok(_) => {
        let is_root = |(path, _): &&(ModuleSpecifier, _)| roots.contains(path);
        old_ids.iter().filter(is_root).map(|(_, id)| *id).collect()
      }
      Err(_) => vec![],
    };
    let first = invalidation.map(|i| i.first_invalidated_by);
    self
      .run_hot_hook("before", |scope| {
        vec![
          to_v8(scope, calls),
          match first {
            Some(first) => to_v8(scope, first),
            None => v8::undefined(scope).into(),
          },
        ]
      })
      .await?;
    self
      .run_hot_hook("dispose", |scope| vec![to_v8(scope, dispose_ids)])
      .await?;

    let mut failed_to_run = false;
    let result = match prepared {
      Ok(prepared) => {
        let result = match self.evaluate_reload(prepared) {
          Ok(evaluation) => {
            let evaluation = evaluation.map(Ok::<_, CoreError>);
            self
              .with_event_loop_promise(evaluation, Default::default())
              .await
              // The event loop has nothing left to do, but the module awaits.
              .or_else(|error| match error.as_kind() {
                CoreErrorKind::PendingPromiseResolution => Ok(Err(error)),
                _ => Err(error),
              })?
          }
          Err(error) => match error.as_kind() {
            CoreErrorKind::ExecutionTerminated => return Err(error),
            _ => Err(error),
          },
        };
        failed_to_run = result.is_err();
        result
      }
      Err(error) => Err(error),
    };

    let mut replaced = vec![];
    let mut gone = vec![];
    if result.is_ok() {
      for (path, old_id) in old_ids {
        match module_map.js_module_id(&path) {
          Some(new_id) => replaced.push((old_id, new_id, path.to_string())),
          None => gone.push((path, old_id)),
        }
      }
    }
    let replaced_ids: Vec<ModuleId> =
      replaced.iter().map(|(old_id, _, _)| *old_id).collect();
    let gone_ids: Vec<ModuleId> = gone.iter().map(|(_, id)| *id).collect();
    // The new modules are in use now, so no other code may run before this.
    self
      .run_hot_hook("after", |scope| {
        let mut modules = vec![];
        let mut error = v8::undefined(scope).into();
        match &result {
          Ok(namespaces) => {
            for (path, namespace) in roots.iter().zip(namespaces) {
              let path = to_v8(scope, path.as_str());
              let namespace = v8::Local::new(scope, namespace).into();
              let pair = [path, namespace];
              modules.push(v8::Array::new_with_elements(scope, &pair).into());
            }
          }
          Err(e) => {
            let paths: Vec<_> = roots.iter().map(|r| r.as_str()).collect();
            let message = format!("Failed to reload {}: {e}", paths.join(", "));
            let stack = message.clone();
            error = to_v8(
              scope,
              serde_json::json!({ "message": message, "stack": stack }),
            );
          }
        }
        vec![
          to_v8(scope, replaced),
          v8::Array::new_with_elements(scope, &modules).into(),
          to_v8(scope, gone_ids),
          error,
        ]
      })
      .await?;

    if let Err(error) = &result {
      let is_circular = failed_to_run && {
        let data = module_map.get_data().borrow();
        boundaries
          .iter()
          .any(|boundary| is_within_circular_import(&data, boundary))
      };
      let mut updates = module_map.hot.updates.borrow_mut();
      updates.changed.clear();
      updates.failed.extend(starts);
      let reason = if is_circular {
        // As in browsers: a fresh start may get the order right.
        "modules that import each other failed to reload"
      } else if is_address_in_use(error) {
        // Most likely by an older copy, which failed after it had started a
        // server or has no disposer. No new code can stop that one. Vite has
        // no such case, because pages don't listen.
        "the new code needs an address that is still in use"
      } else {
        return Ok(None);
      };
      return Ok(Some(HotUpdate::Restart {
        reason: reason.to_string(),
      }));
    }
    {
      let mut updates = module_map.hot.updates.borrow_mut();
      updates.changed.clear();
      let data = module_map.get_data().borrow();
      updates
        .unused
        .extend(replaced_ids.iter().flat_map(|id| data.static_imports(*id)));
      let loaded = data.loaded_module_specifiers();
      updates
        .updated
        .extend(specifiers.into_iter().filter(|s| loaded.contains(s)));
    }
    self.prune_hot(gone).await?;
    Ok(None)
  }

  /// Cleans up after modules that nothing imports any more: `gone`, which are
  /// already evicted, and the ones in `HotUpdates::unused` for which it's true.
  ///
  /// Like Vite, this doesn't go on to what those import. Unlike Vite, modules
  /// that have nothing to clean up stay loaded.
  async fn prune_hot(
    &mut self,
    gone: Vec<(ModuleSpecifier, ModuleId)>,
  ) -> Result<(), CoreError> {
    let module_map = self.module_map();
    let mut unused = vec![];
    for specifier in
      std::mem::take(&mut module_map.hot.updates.borrow_mut().unused)
    {
      let data = module_map.get_data().borrow();
      let Some(id) = data.get_id(specifier.as_str(), RequestedModuleType::None)
      else {
        continue;
      };
      if !data.info[id].main && data.direct_importers(&specifier).is_empty() {
        unused.push((specifier, id));
      }
    }
    let gone_count = gone.len();
    let mut modules = gone;
    modules.extend(unused);
    let needs_prune: Vec<bool> = {
      crate::scope!(scope, self);
      modules
        .iter()
        .map(|(_, id)| {
          let id = to_v8(scope, *id);
          module_map
            .call_hot_hook(scope, "needsPrune", &[id])
            .is_some_and(|needs_prune| needs_prune.is_true())
        })
        .collect()
    };
    let mut pruned = vec![];
    let mut to_evict = vec![];
    for (index, (module, needs_prune)) in
      modules.into_iter().zip(needs_prune).enumerate()
    {
      if needs_prune {
        if index >= gone_count {
          to_evict.push(module.0.clone());
        }
        pruned.push(module);
      }
    }
    if pruned.is_empty() {
      return Ok(());
    }
    let paths: Vec<_> = pruned.iter().map(|(path, _)| path.as_str()).collect();
    self
      .notify_hot(
        "vite:beforePrune",
        serde_json::json!({ "type": "prune", "paths": paths }),
      )
      .await?;
    // If a module is imported again later, it has to run again.
    if !to_evict.is_empty() {
      crate::scope!(scope, self);
      match module_map.begin_reload(scope, &to_evict) {
        Ok(eviction) => eviction.commit(),
        // Something is loading, which may be about to import them.
        Err(_) => {
          pruned.retain(|(path, _)| !to_evict.contains(path));
          module_map.hot.updates.borrow_mut().unused.extend(to_evict);
        }
      }
    }
    let ids: Vec<ModuleId> = pruned.into_iter().map(|(_, id)| id).collect();
    self
      .run_hot_hook("prune", |scope| vec![to_v8(scope, ids)])
      .await
  }

  async fn notify_hot(
    &mut self,
    event: &str,
    payload: serde_json::Value,
  ) -> Result<(), CoreError> {
    if self.module_map().hot.hooks.borrow().is_none() {
      return Ok(());
    }
    self
      .run_hot_hook("notify", |scope| {
        vec![to_v8(scope, event), to_v8(scope, payload)]
      })
      .await
  }

  /// Calls an async function of `hot.js` and runs the event loop until it is
  /// done.
  async fn run_hot_hook(
    &mut self,
    name: &str,
    args: impl for<'s> FnOnce(
      &mut v8::PinScope<'s, '_>,
    ) -> Vec<v8::Local<'s, v8::Value>>,
  ) -> Result<(), CoreError> {
    let module_map = self.module_map();
    let done = {
      crate::scope!(scope, self);
      // Don't let callbacks inherit the async context of whatever ran last.
      let undefined = v8::undefined(scope);
      scope.set_continuation_preserved_embedder_data(undefined.into());
      let args = args(scope);
      let Some(promise) = module_map.call_hot_hook(scope, name, &args) else {
        return Err(CoreErrorKind::ExecutionTerminated.into_box());
      };
      let promise = v8::Global::new(scope, promise);
      Self::scoped_resolve(scope, promise)
    };
    match self.with_event_loop_promise(done, Default::default()).await {
      Ok(_) => Ok(()),
      Err(error) => match error.as_kind() {
        // The callback will never finish, because the event loop has nothing
        // left to do. That mustn't keep the program from being updated.
        CoreErrorKind::PendingPromiseResolution => {
          crate::scope!(scope, self);
          let message = to_v8(
            scope,
            "An import.meta.hot callback returned a promise that never settles",
          );
          module_map.call_hot_hook(scope, "report", &[message]);
          Ok(())
        }
        _ => Err(error),
      },
    }
  }
}
