// Copyright 2018-2026 the Deno authors. MIT license.

//! Reloading modules that are already loaded, for hot module replacement.
//! (Ende only.)

use std::rc::Rc;

use super::ModuleMap;
use super::is_internal_module_specifier;
use crate::ModuleSpecifier;
use crate::error::CoreError;
use crate::error::CoreErrorKind;
use crate::error::JsError;
use crate::modules::ModuleConcreteError;
use crate::modules::ModuleId;
use crate::modules::ReloadRefusal;
use crate::modules::RequestedModuleType;
use crate::runtime::JsRealm;

/// A reload in progress. Unless [`ModuleReload::commit`] is called, dropping it
/// puts back what the reload replaced, so a reload that fails or is cancelled
/// at any point leaves the module map as it was.
pub(crate) struct ModuleReload {
  module_map: Rc<ModuleMap>,
  /// The source map URLs of the evicted modules.
  source_map_urls: Vec<(String, Option<String>)>,
}

impl ModuleReload {
  /// Run `f`, treating the modules it registers as part of the reload.
  pub(crate) fn record<T>(&self, f: impl FnOnce() -> T) -> T {
    let data = self.module_map.get_data();
    data.borrow_mut().set_recording_reload(true);
    let result = f();
    data.borrow_mut().set_recording_reload(false);
    result
  }

  /// To be called when the new modules are registered, before they run.
  pub(crate) fn loaded(&self) {
    self.module_map.get_data().borrow_mut().move_main_module();
    // A stack trace of old code may have filled the caches during the load.
    self.module_map.source_mapper.borrow_mut().clear_caches();
  }

  /// To be called before the new modules run.
  pub(crate) fn evaluating(&self) {
    self
      .module_map
      .get_data()
      .borrow_mut()
      .set_evaluating_reload();
  }

  /// Keep the new modules.
  pub(crate) fn commit(self) {
    self.module_map.get_data().borrow_mut().finish_reload();
  }
}

impl Drop for ModuleReload {
  fn drop(&mut self) {
    let data = self.module_map.get_data();
    // Committed, or the module map was destroyed.
    if !data.borrow().is_reloading() {
      return;
    }
    let registered = data.borrow_mut().restore_evicted();
    let mut source_mapper = self.module_map.source_mapper.borrow_mut();
    for name in registered {
      source_mapper.replace_source_map_url(&name, None);
    }
    for (name, url) in self.source_map_urls.drain(..) {
      source_mapper.replace_source_map_url(&name, url);
    }
    source_mapper.clear_caches();
  }
}

/// New modules that are loaded and linked, but haven't run.
pub(crate) struct PreparedReload {
  pub(crate) reload: ModuleReload,
  pub(crate) root_ids: Vec<ModuleId>,
}

impl ModuleMap {
  /// See [`crate::JsRuntime::loaded_module_specifiers`].
  pub(crate) fn loaded_module_specifiers(&self) -> Vec<ModuleSpecifier> {
    self.get_data().borrow().loaded_module_specifiers()
  }

  /// See [`crate::JsRuntime::direct_importers`].
  pub(crate) fn direct_importers(
    &self,
    specifier: &ModuleSpecifier,
  ) -> Vec<ModuleSpecifier> {
    self.get_data().borrow().direct_importers(specifier)
  }

  /// The type to load `specifier` with again.
  pub(crate) fn registered_type(
    &self,
    specifier: &ModuleSpecifier,
  ) -> RequestedModuleType {
    self.get_data().borrow().registered_type(specifier)
  }

  /// Evict `specifiers` to load them again, unless that can't be done safely.
  pub(crate) fn begin_reload(
    self: &Rc<Self>,
    scope: &mut v8::PinScope,
    specifiers: &[ModuleSpecifier],
  ) -> Result<ModuleReload, CoreError> {
    let refusal = |reason: String, is_temporary: bool| {
      CoreErrorKind::Module(ModuleConcreteError::ReloadRefused(ReloadRefusal {
        reason,
        is_temporary,
      }))
      .into_box()
    };
    let refuse = |reason: String| refusal(reason, false);
    let refuse_for_now = |reason: String| refusal(reason, true);
    if !self.hmr_enabled {
      return Err(refuse("hot module replacement is not enabled".into()));
    }
    let names = self.get_data().borrow().canonical_names(specifiers);
    if let Some(name) =
      names.iter().find(|name| is_internal_module_specifier(name))
    {
      return Err(refuse(format!("{name} is part of the runtime")));
    }
    if self.get_data().borrow().is_reloading() {
      return Err(refuse_for_now("another reload hasn't finished".into()));
    }
    // An import that is still loading may have found modules that are about to
    // be evicted, and links to them by name later.
    if self.has_pending_dynamic_imports() {
      return Err(refuse_for_now("a dynamic import is still loading".into()));
    }
    let ids = self.get_data().borrow().live_module_ids(&names);
    for id in ids {
      if self.is_evaluation_pending(scope, id) {
        return Err(refuse_for_now(format!(
          "{} is still being evaluated",
          self.get_name_by_id(id).unwrap()
        )));
      }
    }

    self.get_data().borrow_mut().evict_modules(&names);
    let mut source_mapper = self.source_mapper.borrow_mut();
    let source_map_urls = names
      .into_iter()
      .map(|name| {
        let url = source_mapper.replace_source_map_url(&name, None);
        (name, url)
      })
      .collect();
    Ok(ModuleReload {
      module_map: self.clone(),
      source_map_urls,
    })
  }

  /// Whether a top-level await in the module or its dependencies hasn't
  /// finished.
  fn is_evaluation_pending(
    &self,
    scope: &mut v8::PinScope,
    id: ModuleId,
  ) -> bool {
    let module = self.get_module(scope, id).unwrap();
    // V8 also calls a module `Evaluated` while it awaits. Evaluating such a
    // module again only returns its promise.
    if module.get_status() != v8::ModuleStatus::Evaluated
      || !module.is_graph_async()
    {
      return false;
    }
    let Some(promise) = module
      .evaluate(scope)
      .and_then(|value| v8::Local::<v8::Promise>::try_from(value).ok())
    else {
      return false;
    };
    // V8 makes the promise now if the module was only ever imported by others.
    // Whoever started the evaluation reports its errors.
    promise.mark_as_handled();
    promise.state() == v8::PromiseState::Pending
  }

  /// Start evaluating a linked module. Returns its promise, or the error if it
  /// failed without awaiting anything.
  pub(crate) fn evaluate_reloaded_module(
    &self,
    scope: &mut v8::PinScope,
    id: ModuleId,
  ) -> Result<v8::Global<v8::Value>, CoreError> {
    let module = self.get_module(scope, id).unwrap();
    // Don't let the module inherit the async context of whatever ran last.
    let undefined = v8::undefined(scope);
    scope.set_continuation_preserved_embedder_data(undefined.into());
    // See `dynamic_import_module_evaluate`.
    self.evaluating_top_level.set(true);
    let value = module.evaluate(scope);
    self.evaluating_top_level.set(false);
    let Some(value) = value else {
      return Err(CoreErrorKind::ExecutionTerminated.into_box());
    };
    // A termination that was requested only takes effect when more code runs.
    // Until then, it looks as if the module had thrown an error.
    let source = v8::String::empty(scope);
    let script = v8::Script::compile(scope, source, None);
    if script.and_then(|script| script.run(scope)).is_none() {
      return Err(CoreErrorKind::ExecutionTerminated.into_box());
    }
    let promise = v8::Local::<v8::Promise>::try_from(value)
      .expect("Expected to get promise as module evaluation result");
    if promise.state() == v8::PromiseState::Rejected {
      promise.mark_as_handled();
      JsRealm::exception_state_from_scope(scope).track_promise_rejection(
        scope,
        promise,
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject,
        None,
      );
      let exception = promise.result(scope);
      return Err(
        CoreErrorKind::Js(JsError::from_v8_exception(scope, exception))
          .into_box(),
      );
    }
    Ok(v8::Global::new(scope, value))
  }
}
