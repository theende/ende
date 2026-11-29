// Copyright 2018-2026 the Deno authors. MIT license.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use deno_error::JsErrorBox;
use ende_core::CancelFuture;
use ende_core::CancelHandle;
use ende_core::DetachedBuffer;
use ende_core::FromV8;
use ende_core::JsBuffer;
use ende_core::JsRuntimeInspector;
use ende_core::ModuleSpecifier;
use ende_core::OpState;
use ende_core::op2;
use ende_core::v8;
use ende_permissions::ChildPermissionsArg;
use ende_permissions::PermissionsContainer;
use ende_web::Blob;
use ende_web::BlobStoreTrait;
use ende_web::JsMessageData;
use ende_web::MessagePortError;
use ende_web::RecvMessageData;
use ende_web::deserialize_js_transferables;
use log::debug;

use crate::ops::TestingFeaturesEnabled;
use crate::tokio_util::create_and_run_current_thread;
use crate::web_worker::SendableWebWorkerHandle;
use crate::web_worker::WebWorker;
use crate::web_worker::WebWorkerHandle;
use crate::web_worker::WorkerControlEvent;
use crate::web_worker::WorkerId;
use crate::web_worker::WorkerMetadata;
use crate::web_worker::WorkerThreadType;
use crate::web_worker::run_web_worker;
use crate::worker::FormatJsErrorFn;

pub const UNSTABLE_FEATURE_NAME: &str = "worker-options";

/// Default OS stack size for the thread a worker's isolate runs on.
///
/// This is what `resourceLimits.stackSizeMb` reports back to JS: without
/// setting it here the thread would get Rust's 2MB default while we told the
/// user it was 4MB. 2MB also leaves very little native headroom above V8's own JS stack limit
/// (`--stack-size`, 1MB by default), so a raised `--stack-size` overflows the
/// OS stack and aborts the process instead of raising `RangeError`.
const DEFAULT_WORKER_STACK_SIZE_MB: usize = 4;

/// V8 resource limits for worker isolates, matching Node.js `resourceLimits`.
#[derive(FromV8, Default, Clone)]
pub struct ResourceLimits {
  pub max_young_generation_size_mb: Option<usize>,
  pub max_old_generation_size_mb: Option<usize>,
  pub code_range_size_mb: Option<usize>,
  pub stack_size_mb: Option<usize>,
}

pub struct CreateWebWorkerArgs {
  pub name: String,
  pub worker_id: WorkerId,
  pub parent_permissions: PermissionsContainer,
  pub permissions: PermissionsContainer,
  pub main_module: ModuleSpecifier,
  pub worker_type: WorkerThreadType,
  pub close_on_idle: bool,
  pub maybe_worker_metadata: Option<WorkerMetadata>,
  /// Captured root blob for `main_module`; paired with `main_module` by the
  /// worker's loader/handle. Blob dependencies are intentionally resolved
  /// normally by their own URLs.
  pub maybe_main_module_blob: Option<Arc<Blob>>,
  pub resource_limits: Option<ResourceLimits>,
  pub wait_for_debugger_on_start: bool,
  pub wait_for_page_wait_for_debugger: bool,
  /// For the worker of a sandboxed extension (`extension:@scope/name`), the
  /// extension's name. Its module loader then fetches the extension's static
  /// graph with `parent_permissions` alone, never with `permissions`.
  pub extension_name: Option<String>,
  /// For the worker of a sandboxed package (`isolate` in ende.json), the
  /// rule's matcher. Its module loader then serves only that sandbox's code.
  pub sandbox_rule: Option<String>,
}

/// The worker a sandboxed extension (`extension:@scope/name`) runs in.
pub struct ExtensionWorkerSpec {
  /// The module the worker starts: it imports the extension and serves the
  /// host's calls.
  pub main_module: ModuleSpecifier,
  /// The extension's own permissions: what the app grants it intersected
  /// with what its manifest asks for. Never prompts.
  pub permissions: PermissionsContainer,
  /// What the extension's static module graph is fetched with.
  pub loader_permissions: PermissionsContainer,
}

/// Describes the workers of the extensions the app declares. Only the main
/// thread has one, so neither a web worker nor an extension can start an
/// extension worker.
pub trait ExtensionWorkerProvider: Send + Sync {
  /// The worker for the declared extension `name`. Its permissions come from
  /// the app's configuration alone; nothing passed from JS can choose them.
  fn worker_spec(&self, name: &str) -> Result<ExtensionWorkerSpec, JsErrorBox>;
}

/// Put into the main thread's `OpState` when the app declares extensions.
#[derive(Clone)]
pub struct ExtensionWorkerHost(pub Arc<dyn ExtensionWorkerProvider>);

/// The worker a sandboxed package (an `isolate` rule in ende.json) runs in.
pub struct SandboxWorkerSpec {
  /// The module the worker starts: it imports the sandbox's entry modules
  /// when the app asks and serves the app's calls.
  pub main_module: ModuleSpecifier,
  /// The sandbox's own permissions: its grant, never prompting, with the
  /// paths no sandbox may write denied. The worker checks these and the
  /// app's live permissions (see `PermissionsContainer::chained_to`).
  pub permissions: PermissionsContainer,
}

/// Describes the workers of the sandboxes the app declares (`isolate` in
/// ende.json). Only the main thread has one, so neither a web worker nor a
/// sandbox can start a sandbox's worker.
pub trait SandboxWorkerProvider: Send + Sync {
  /// The worker for the rule whose matcher is `rule`. Its permissions come
  /// from the app's configuration alone; nothing passed from JS can choose
  /// them.
  fn worker_spec(&self, rule: &str) -> Result<SandboxWorkerSpec, JsErrorBox>;

  /// Errors unless a write root on `folder` may be passed into the sandbox
  /// of `rule`: it may hold no more than a write grant may (rule B), since
  /// the sandbox writes through it with its opener's authority.
  fn check_write_root(
    &self,
    rule: &str,
    folder: &std::path::Path,
  ) -> Result<(), JsErrorBox>;
}

/// Put into the main thread's `OpState` when the app declares `isolate`
/// rules.
#[derive(Clone)]
pub struct SandboxWorkerHost(pub Arc<dyn SandboxWorkerProvider>);

pub type CreateWebWorkerCb = dyn Fn(CreateWebWorkerArgs) -> (WebWorker, SendableWebWorkerHandle)
  + Sync
  + Send;

/// A holder for callback that is used to create a new
/// WebWorker. It's a struct instead of a type alias
/// because `GothamState` used in `OpState` overrides
/// value if type aliases have the same underlying type
#[derive(Clone)]
struct CreateWebWorkerCbHolder(Arc<CreateWebWorkerCb>);

#[derive(Clone)]
struct FormatJsErrorFnHolder(Option<Arc<FormatJsErrorFn>>);

pub struct WorkerThread {
  worker_handle: WebWorkerHandle,
  cancel_handle: Rc<CancelHandle>,

  // A WorkerThread that hasn't been explicitly terminated can only be removed
  // from the WorkersTable once close messages have been received for both the
  // control and message channels. See `close_channel`.
  ctrl_closed: bool,
  message_closed: bool,
  termination_requested: bool,
  /// For a sandbox's worker, its rule: a write root posted to it is checked
  /// first (see `op_host_post_message`).
  sandbox_rule: Option<String>,
  /// For a sandbox's worker, the waker `op_host_recv_message` last waited
  /// with, so that `op_host_recv_message_blocking`, which takes its place in
  /// the channel while it blocks, can wake it to wait again.
  recv_waker: Option<Rc<RefCell<Option<std::task::Waker>>>>,
}

impl WorkerThread {
  fn request_termination(&mut self) {
    self.termination_requested = true;
    self.worker_handle.clone().terminate();
  }

  fn finish_termination(self) {
    // Cancel recv ops when terminating the worker, so they don't show up as
    // pending ops.
    self.cancel_handle.cancel();
  }
}

impl Drop for WorkerThread {
  fn drop(&mut self) {
    self.worker_handle.clone().terminate();
  }
}

pub type WorkersTable = HashMap<WorkerId, WorkerThread>;

ende_core::extension!(
  ende_worker_host,
  ops = [
    op_create_worker,
    op_create_extension_worker,
    op_create_sandbox_worker,
    op_sandbox_function_origin,
    op_sandbox_own_names,
    op_host_terminate_worker,
    op_host_post_message,
    op_host_recv_ctrl,
    op_host_post_message_raw,
    op_host_recv_message,
    op_host_recv_message_sync,
    op_host_recv_message_blocking,
  ],
  options = {
    create_web_worker_cb: Arc<CreateWebWorkerCb>,
    format_js_error_fn: Option<Arc<FormatJsErrorFn>>,
  },
  state = |state, options| {
    state.put::<WorkersTable>(WorkersTable::default());

    let create_web_worker_cb_holder =
      CreateWebWorkerCbHolder(options.create_web_worker_cb);
    state.put::<CreateWebWorkerCbHolder>(create_web_worker_cb_holder);
    let format_js_error_fn_holder =
      FormatJsErrorFnHolder(options.format_js_error_fn);
    state.put::<FormatJsErrorFnHolder>(format_js_error_fn_holder);
  },
);

#[derive(FromV8)]
pub struct CreateWorkerArgs {
  has_source_code: bool,
  name: Option<String>,
  #[from_v8(serde)]
  permissions: Option<ChildPermissionsArg>,
  source_code: String,
  specifier: String,
  #[from_v8(serde)]
  worker_type: WorkerThreadType,
  close_on_idle: bool,
  resource_limits: Option<ResourceLimits>,
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum CreateWorkerError {
  #[class("DOMExceptionNotSupportedError")]
  #[error("Classic workers are not supported.")]
  ClassicWorkers,
  /// A worker started from a `blob:` URL a sandbox or extension created,
  /// on another thread (Ende only; see
  /// `ende_web::check_object_url_code_load`).
  #[class("NotCapable")]
  #[error("{0}")]
  ForeignBlob(String),
  #[class(inherit)]
  #[error(transparent)]
  Permission(ende_permissions::ChildPermissionError),
  #[class(inherit)]
  #[error(transparent)]
  ModuleResolution(#[from] ende_core::ModuleResolutionError),
  #[class(inherit)]
  #[error(transparent)]
  MessagePort(#[from] MessagePortError),
  #[class(inherit)]
  #[error("{0}")]
  Io(#[from] std::io::Error),
  #[class(inherit)]
  #[error(transparent)]
  Extension(JsErrorBox),
}

/// Create worker as the host
#[op2(stack_trace)]
fn op_create_worker(
  state: &mut OpState,
  #[scoped] args: CreateWorkerArgs,
  #[serde] maybe_worker_metadata: Option<JsMessageData>,
) -> Result<WorkerId, CreateWorkerError> {
  let specifier = args.specifier.clone();
  let maybe_source_code = if args.has_source_code {
    Some(args.source_code.clone())
  } else {
    None
  };
  let args_name = args.name;
  let worker_type = args.worker_type;
  if let WorkerThreadType::Classic = worker_type
    && let TestingFeaturesEnabled(false) = state.borrow()
  {
    return Err(CreateWorkerError::ClassicWorkers);
  }

  if args.permissions.is_some() {
    super::check_unstable(
      state,
      UNSTABLE_FEATURE_NAME,
      "Worker.ende.permissions",
    );
  }

  let parent_permissions = state.borrow_mut::<PermissionsContainer>();
  let worker_permissions = if let Some(child_permissions_arg) = args.permissions
  {
    parent_permissions
      .create_child_permissions(child_permissions_arg)
      .map_err(CreateWorkerError::Permission)?
  } else {
    parent_permissions.clone()
  };
  let parent_permissions = parent_permissions.clone();
  let module_specifier = ende_core::resolve_url(&specifier)?;
  spawn_worker(
    state,
    SpawnWorker {
      name: args_name.unwrap_or_default(),
      parent_permissions,
      permissions: worker_permissions,
      module_specifier,
      maybe_source_code,
      worker_type,
      close_on_idle: args.close_on_idle,
      maybe_worker_metadata,
      resource_limits: args.resource_limits,
      extension_name: None,
      sandbox_rule: None,
    },
  )
}

/// Starts the worker of the declared extension `name` (see
/// [`ExtensionWorkerProvider`]). Only the main thread can: elsewhere there is
/// no provider.
#[op2(stack_trace)]
fn op_create_extension_worker(
  state: &mut OpState,
  #[string] name: String,
) -> Result<WorkerId, CreateWorkerError> {
  let Some(host) = state.try_borrow::<ExtensionWorkerHost>().cloned() else {
    return Err(CreateWorkerError::Extension(JsErrorBox::type_error(
      format!(
        "Extensions can only be imported in the main thread, not in a worker: \"extension:{name}\""
      ),
    )));
  };
  let spec = host
    .0
    .worker_spec(&name)
    .map_err(CreateWorkerError::Extension)?;
  spawn_worker(
    state,
    SpawnWorker {
      name: format!("extension:{name}"),
      parent_permissions: spec.loader_permissions,
      permissions: spec.permissions,
      module_specifier: spec.main_module,
      maybe_source_code: None,
      worker_type: WorkerThreadType::Module,
      close_on_idle: false,
      maybe_worker_metadata: None,
      resource_limits: None,
      extension_name: Some(name),
      sandbox_rule: None,
    },
  )
}

/// Starts the worker of the sandbox of `isolate` rule `rule` (see
/// [`SandboxWorkerProvider`]). Only the main thread and a sandbox's own
/// worker can: elsewhere there is no provider. The worker's permissions are
/// the rule's grant chained to the app's own, so they never exceed the
/// app's, now or after a revoke. Started from a sandbox's worker (a nested
/// rule: one rule's package imported from inside another's sandbox), they
/// are chained to that sandbox's instead, which is chained to the app's, so
/// they never exceed the sandbox that imports it either. (Ende only.)
#[op2(stack_trace)]
fn op_create_sandbox_worker(
  state: &mut OpState,
  #[string] rule: String,
) -> Result<WorkerId, CreateWorkerError> {
  let Some(host) = state.try_borrow::<SandboxWorkerHost>().cloned() else {
    return Err(CreateWorkerError::Extension(JsErrorBox::type_error(
      format!(
        "Sandboxed packages can only be imported in the main thread or a sandbox's own worker, not in a worker it starts: isolate[\"{rule}\"]"
      ),
    )));
  };
  let enclosing = match ende_permissions::current_thread_label() {
    Some(ende_permissions::ThreadLabel::Sandbox(outer)) => Some(outer),
    _ => None,
  };
  if let Some(outer) = &enclosing {
    // A sandbox that encloses this one, or this one itself: running it
    // again inside would loop, and could only narrow it further.
    let mut chain = vec![outer.clone()];
    chain.extend(state.borrow::<PermissionsContainer>().enclosing_sandboxes());
    if chain.contains(&rule) {
      chain.reverse();
      return Err(CreateWorkerError::Extension(JsErrorBox::type_error(
        format!(
          "isolate[\"{rule}\"] is imported from inside the sandbox of isolate[\"{outer}\"], which runs inside isolate[\"{rule}\"] already ({}). Sandboxes can nest, but not in a cycle: change the rules so that one sandbox holds both packages",
          chain
            .iter()
            .map(|rule| format!("isolate[\"{rule}\"]"))
            .collect::<Vec<_>>()
            .join(" > ")
        ),
      )));
    }
  }
  let spec = host
    .0
    .worker_spec(&rule)
    .map_err(CreateWorkerError::Extension)?;
  if !state.has::<ende_permissions::AppPermissions>() {
    let own = state.borrow::<PermissionsContainer>().clone();
    state.put(match enclosing {
      Some(outer) => ende_permissions::AppPermissions::enclosing(own, outer),
      None => ende_permissions::AppPermissions::new(own),
    });
  }
  let app = state.borrow::<ende_permissions::AppPermissions>().clone();
  let permissions = spec.permissions.chained_to(app);
  spawn_worker(
    state,
    SpawnWorker {
      name: format!("isolate[\"{rule}\"]"),
      parent_permissions: permissions.clone(),
      permissions,
      module_specifier: spec.main_module,
      maybe_source_code: None,
      worker_type: WorkerThreadType::Module,
      close_on_idle: false,
      maybe_worker_metadata: None,
      resource_limits: None,
      extension_name: None,
      sandbox_rule: Some(rule),
    },
  )
}

/// Where the function `value` was defined: the name of the module the
/// loader loaded that defines it; or, for Ende's own code that isn't one
/// (`ext:`/`node:` scripts), its script's resource name, which only names
/// it in errors. `None` for a native or bound function, code `eval` or
/// `new Function` made (whatever `//# sourceURL=` it claims: V8's resource
/// name follows that comment, the module map doesn't), or not a function.
/// The sandbox proxy uses it to let only the sender's own code cross into a
/// sandbox as a handle (see `runtime/js/11_workers.js`). (Ende only.)
#[op2]
#[string]
fn op_sandbox_function_origin<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  value: v8::Local<'s, v8::Value>,
) -> Option<String> {
  let function = v8::Local::<v8::Function>::try_from(value).ok()?;
  let script_id = function.script_id();
  if let Some(name) = ende_core::loaded_module_name_of_script(scope, script_id)
  {
    return Some(name);
  }
  if script_id <= 0 {
    return None;
  }
  let name = function.get_script_origin(scope).resource_name()?;
  let name = name.is_string().then(|| name.to_rust_string_lossy(scope))?;
  (name.starts_with("ext:") || name.starts_with("node:")).then_some(name)
}

/// The own string-keyed property names of the object `value`, without its
/// indices, so that listing a large typed array's costs nothing; `null` if
/// they can't be listed. The sandbox proxy uses it to find methods attached
/// to built-in data sent into a sandbox (see `runtime/js/11_workers.js`).
/// (Ende only.)
#[op2]
fn op_sandbox_own_names<'s>(
  scope: &mut v8::PinScope<'s, '_>,
  value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
  v8::Local::<v8::Object>::try_from(value)
    .ok()
    .and_then(|object| {
      object.get_property_names(
        scope,
        v8::GetPropertyNamesArgs {
          mode: v8::KeyCollectionMode::OwnOnly,
          property_filter: v8::PropertyFilter::SKIP_SYMBOLS,
          index_filter: v8::IndexFilter::SkipIndices,
          key_conversion: v8::KeyConversionMode::ConvertToString,
        },
      )
    })
    .map(Into::into)
    .unwrap_or_else(|| v8::null(scope).into())
}

struct SpawnWorker {
  name: String,
  parent_permissions: PermissionsContainer,
  permissions: PermissionsContainer,
  module_specifier: ModuleSpecifier,
  maybe_source_code: Option<String>,
  worker_type: WorkerThreadType,
  close_on_idle: bool,
  maybe_worker_metadata: Option<JsMessageData>,
  resource_limits: Option<ResourceLimits>,
  extension_name: Option<String>,
  sandbox_rule: Option<String>,
}

fn spawn_worker(
  state: &mut OpState,
  spawn: SpawnWorker,
) -> Result<WorkerId, CreateWorkerError> {
  let SpawnWorker {
    name: worker_name,
    parent_permissions,
    permissions: worker_permissions,
    module_specifier,
    maybe_source_code,
    worker_type,
    close_on_idle,
    maybe_worker_metadata,
    resource_limits,
    extension_name,
    sandbox_rule,
  } = spawn;
  let create_web_worker_cb = state.borrow::<CreateWebWorkerCbHolder>().clone();
  let format_js_error_fn = state.borrow::<FormatJsErrorFnHolder>().clone();
  let wait_for_debugger_on_start = state
    .try_borrow::<Rc<JsRuntimeInspector>>()
    .map(|inspector| inspector.should_wait_for_debugger_on_worker_start())
    .unwrap_or(false);
  let wait_for_page_wait_for_debugger = state
    .try_borrow::<Rc<JsRuntimeInspector>>()
    .map(|inspector| {
      inspector.should_wait_for_page_wait_for_debugger_on_worker_start()
    })
    .unwrap_or(false);
  let worker_id = WorkerId::new();

  // Synchronously capture the root blob so a racing `URL.revokeObjectURL`
  // after `new Worker(blobUrl)` can't make the worker load fail (see #26142).
  // This anchors only the worker root; blob URL dependencies still resolve
  // through the normal blob store at load time.
  let maybe_main_module_blob = if module_specifier.scheme() == "blob" {
    // A sandbox's or extension's blob never starts a worker elsewhere
    // (Ende only). Checked here, where the root is captured: the worker's
    // loader checks it again, but a revoke between the two mustn't matter,
    // and the worker gets this thread's label, so this is its check.
    ende_web::check_object_url_code_load(&module_specifier)
      .map_err(CreateWorkerError::ForeignBlob)?;
    let blob_store = state.borrow::<Arc<dyn BlobStoreTrait>>();
    blob_store.get_object_url(module_specifier.clone())
  } else {
    None
  };

  let (handle_sender, handle_receiver) =
    std::sync::mpsc::sync_channel::<SendableWebWorkerHandle>(1);

  // Setup new thread. stackSizeMb from resourceLimits wins, matching Node.js
  // behavior; otherwise the isolate thread gets the default above rather than
  // Rust's smaller 2MB one.
  let stack_size_mb = resource_limits
    .as_ref()
    .and_then(|limits| limits.stack_size_mb.filter(|&v| v > 0))
    .unwrap_or(DEFAULT_WORKER_STACK_SIZE_MB);
  let thread_builder = std::thread::Builder::new()
    .name(format!("{worker_id}"))
    .stack_size(stack_size_mb * 1024 * 1024);
  let maybe_worker_metadata = if let Some(data) = maybe_worker_metadata {
    let transferables =
      deserialize_js_transferables(state, data.transferables)?;
    Some(WorkerMetadata {
      buffer: data.data,
      transferables,
    })
  } else {
    None
  };
  // A worker started by an extension or a sandbox runs on their behalf:
  // its permission errors name them, and it doesn't prompt or take the
  // broker's "allow" either. (Divergence from upstream, which has neither.)
  let thread_label = match (&extension_name, &sandbox_rule) {
    (Some(name), _) => {
      Some(ende_permissions::ThreadLabel::Extension(name.clone()))
    }
    (None, Some(rule)) => {
      Some(ende_permissions::ThreadLabel::Sandbox(rule.clone()))
    }
    (None, None) => ende_permissions::current_thread_label(),
  };
  let posted_roots_checked_for = sandbox_rule.clone();
  // Spawn it
  thread_builder.spawn(move || {
    // Any error inside this block is terminal:
    // - JS worker is useless - meaning it throws an exception and can't do anything else,
    //  all action done upon it should be noops
    // - newly spawned thread exits
    // Permission errors raised on an extension's or a sandbox's thread name
    // it.
    ende_permissions::set_thread_label(thread_label);
    let fut = async move {
      let (worker, external_handle) =
        (create_web_worker_cb.0)(CreateWebWorkerArgs {
          name: worker_name,
          worker_id,
          parent_permissions,
          permissions: worker_permissions,
          main_module: module_specifier.clone(),
          worker_type,
          close_on_idle,
          maybe_worker_metadata,
          maybe_main_module_blob,
          resource_limits,
          wait_for_debugger_on_start,
          wait_for_page_wait_for_debugger,
          extension_name: extension_name.clone(),
          sandbox_rule: sandbox_rule.clone(),
        });

      // Send thread safe handle from newly created worker to host thread
      handle_sender.send(external_handle).unwrap();
      drop(handle_sender);

      // At this point the only method of communication with host
      // is using `worker.internal_channels`.
      //
      // Host can already push messages and interact with worker.
      run_web_worker(
        worker,
        module_specifier,
        maybe_source_code,
        format_js_error_fn.0,
      )
      .await
    };

    let _ = create_and_run_current_thread(fut);

    // After the worker's tokio runtime and JsRuntime/V8 isolate have been
    // dropped, ask the system allocator to release freed memory back to the
    // OS. Without this, glibc in particular holds onto the fragmented heap
    // pages, causing RSS to remain high after many workers are created and
    // destroyed (https://github.com/denoland/deno/issues/26058).
    #[cfg(target_os = "linux")]
    {
      // SAFETY: calling libc function with no preconditions.
      unsafe {
        libc::malloc_trim(0);
      }
    }
  })?;

  // Receive WebWorkerHandle from newly created worker
  let worker_handle = handle_receiver.recv().map_err(|_| {
    std::io::Error::other(
      "Worker thread terminated unexpectedly before initialization completed",
    )
  })?;

  let worker_thread = WorkerThread {
    worker_handle: worker_handle.into(),
    cancel_handle: CancelHandle::new_rc(),
    ctrl_closed: false,
    message_closed: false,
    termination_requested: false,
    recv_waker: posted_roots_checked_for
      .is_some()
      .then(|| Rc::new(RefCell::new(None))),
    sandbox_rule: posted_roots_checked_for,
  };

  // At this point all interactions with worker happen using thread
  // safe handler returned from previous function calls
  state
    .borrow_mut::<WorkersTable>()
    .insert(worker_id, worker_thread);

  Ok(worker_id)
}

#[op2]
fn op_host_terminate_worker(state: &mut OpState, #[scoped] id: WorkerId) {
  match state.borrow_mut::<WorkersTable>().entry(id) {
    std::collections::hash_map::Entry::Occupied(mut entry) => {
      entry.get_mut().request_termination();
    }
    std::collections::hash_map::Entry::Vacant(_) => {
      debug!("tried to terminate non-existent worker {}", id);
    }
  }
}

enum WorkerChannel {
  Ctrl,
  Messages,
}

/// Close a worker's channel. If this results in a worker no longer needing
/// host-side receive ops, the worker will be removed from the workers table.
fn close_channel(
  state: Rc<RefCell<OpState>>,
  id: WorkerId,
  channel: WorkerChannel,
) {
  use std::collections::hash_map::Entry;

  let mut s = state.borrow_mut();
  let workers = s.borrow_mut::<WorkersTable>();

  // `Worker.terminate()` might have been called already, meaning that we won't
  // find the worker in the table - in that case ignore.
  if let Entry::Occupied(mut entry) = workers.entry(id) {
    let remove = {
      let worker_thread = entry.get_mut();
      match channel {
        WorkerChannel::Ctrl => {
          worker_thread.ctrl_closed = true;
          worker_thread.termination_requested || worker_thread.message_closed
        }
        WorkerChannel::Messages => {
          worker_thread.message_closed = true;
          !worker_thread.termination_requested && worker_thread.ctrl_closed
        }
      }
    };

    if remove {
      entry.remove().finish_termination();
    }
  }
}

/// Get control event from guest worker as host
#[op2]
#[serde]
async fn op_host_recv_ctrl(
  state: Rc<RefCell<OpState>>,
  #[scoped] id: WorkerId,
) -> WorkerControlEvent {
  let (worker_handle, cancel_handle) = {
    let state = state.borrow();
    let workers_table = state.borrow::<WorkersTable>();
    let maybe_handle = workers_table.get(&id);
    if let Some(handle) = maybe_handle {
      (handle.worker_handle.clone(), handle.cancel_handle.clone())
    } else {
      // If handle was not found it means worker has already shutdown
      return WorkerControlEvent::Close(0);
    }
  };

  let maybe_event = worker_handle
    .get_control_event()
    .or_cancel(cancel_handle)
    .await;
  match maybe_event {
    Ok(Some(event)) => {
      // Terminal error or close means that worker should be removed from worker table.
      match &event {
        WorkerControlEvent::TerminalError(..)
        | WorkerControlEvent::Close(_) => {
          close_channel(state, id, WorkerChannel::Ctrl);
        }
      }
      event
    }
    Ok(None) => {
      // If there was no event from worker it means it has already been closed.
      close_channel(state, id, WorkerChannel::Ctrl);
      WorkerControlEvent::Close(0)
    }
    Err(_) => {
      // The worker was terminated.
      WorkerControlEvent::Close(0)
    }
  }
}

#[op2]
async fn op_host_recv_message(
  state: Rc<RefCell<OpState>>,
  #[scoped] id: WorkerId,
) -> Result<Option<RecvMessageData>, MessagePortError> {
  let (worker_handle, cancel_handle, recv_waker) = {
    let s = state.borrow();
    let workers_table = s.borrow::<WorkersTable>();
    let maybe_handle = workers_table.get(&id);
    if let Some(handle) = maybe_handle {
      (
        handle.worker_handle.clone(),
        handle.cancel_handle.clone(),
        handle.recv_waker.clone(),
      )
    } else {
      // If handle was not found it means worker has already shutdown
      return Ok(None);
    }
  };

  let mut recv = std::pin::pin!(worker_handle.port.recv(state.clone()));
  let ret = std::future::poll_fn(|cx| {
    if let Some(slot) = &recv_waker {
      *slot.borrow_mut() = Some(cx.waker().clone());
    }
    recv.as_mut().poll(cx)
  })
  .or_cancel(cancel_handle)
  .await;
  match ret {
    Ok(Ok(ret)) => {
      if ret.is_none() {
        close_channel(state, id, WorkerChannel::Messages);
      }
      Ok(ret)
    }
    Ok(Err(err)) => Err(err),
    Err(_) => {
      // The worker was terminated.
      Ok(None)
    }
  }
}

#[op2]
fn op_host_recv_message_sync(
  state: &mut OpState,
  #[scoped] id: WorkerId,
) -> Result<Option<JsMessageData>, MessagePortError> {
  let worker_handle = {
    let workers_table = state.borrow::<WorkersTable>();
    match workers_table.get(&id) {
      Some(handle) => handle.worker_handle.clone(),
      None => return Ok(None),
    }
  };
  worker_handle.port.try_recv_sync(state)
}

/// Waits for the next message from sandbox worker `id`, blocking this
/// thread, for a call into a sandbox whose rule is `"sync": true` (see
/// `requestSync` in `runtime/js/11_workers.js`). `None` once the worker is
/// gone: its side of the channel closes when it stops, so a worker that
/// exits or fails wakes this instead of leaving it blocked. The messages it
/// takes are the ones `op_host_recv_message` would get; that op waits on the
/// same channel, so it is woken afterwards to wait again. (Ende only.)
#[op2]
#[serde]
fn op_host_recv_message_blocking(
  state: &mut OpState,
  #[scoped] id: WorkerId,
) -> Result<Option<JsMessageData>, MessagePortError> {
  let (worker_handle, recv_waker) = {
    let workers_table = state.borrow::<WorkersTable>();
    match workers_table.get(&id) {
      Some(handle) => (handle.worker_handle.clone(), handle.recv_waker.clone()),
      None => return Ok(None),
    }
  };
  let Some(recv_waker) = recv_waker else {
    return Err(MessagePortError::Generic(JsErrorBox::type_error(
      "Only a sandbox's worker is waited for this way",
    )));
  };
  let received = recv_blocking(&worker_handle.port.rx);
  // Polling put this thread's waker in the channel in place of the
  // event loop's, so wake that one: its receive polls again, and waits.
  if let Some(waker) = recv_waker.borrow_mut().take() {
    waker.wake();
  }
  Ok(received.map(|(data, transferables)| JsMessageData {
    data,
    transferables: ende_web::serialize_transferables(state, transferables),
  }))
}

/// The next message of `rx`, blocking this thread until one comes; `None`
/// once every sender is gone.
fn recv_blocking<T>(
  rx: &RefCell<tokio::sync::mpsc::UnboundedReceiver<T>>,
) -> Option<T> {
  let waker =
    std::task::Waker::from(Arc::new(ThreadWaker(std::thread::current())));
  let mut cx = std::task::Context::from_waker(&waker);
  // Unconstrained: this runs inside the event loop's task, and a channel
  // polled as that task answers `Pending` (and wakes at once) when its
  // tokio budget is spent, which can't be renewed while this blocks, so the
  // loop below would spin forever.
  let recv = std::future::poll_fn(|cx| rx.borrow_mut().poll_recv(cx));
  let mut recv = std::pin::pin!(tokio::task::unconstrained(recv));
  loop {
    match recv.as_mut().poll(&mut cx) {
      std::task::Poll::Ready(received) => return received,
      // Woken by the sender, or spuriously: poll again.
      std::task::Poll::Pending => std::thread::park(),
    }
  }
}

/// Wakes a thread parked in `recv_blocking`.
struct ThreadWaker(std::thread::Thread);

impl std::task::Wake for ThreadWaker {
  fn wake(self: Arc<Self>) {
    self.0.unpark();
  }
}

/// Post message to guest worker as host
#[op2]
fn op_host_post_message(
  state: &mut OpState,
  #[scoped] id: WorkerId,
  #[serde] data: JsMessageData,
) -> Result<(), MessagePortError> {
  if let Some(worker_thread) = state.borrow::<WorkersTable>().get(&id) {
    debug!("post message to worker {}", id);
    let worker_handle = worker_thread.worker_handle.clone();
    if let Some(rule) = worker_thread.sandbox_rule.clone() {
      check_roots_into_sandbox(state, &rule, &data.transferables)?;
    }
    worker_handle.port.send(state, data)?;
  } else {
    debug!("tried to post message to non-existent worker {}", id);
  }
  Ok(())
}

/// A write root posted to the sandbox of `rule` carries its opener's
/// authority there, so it may hold no more than a write grant may (rule B,
/// see `SandboxWorkerProvider::check_write_root`); checked here, where the
/// root leaves for the sandbox, so no path into a sandbox skips it.
/// (Ende only.)
fn check_roots_into_sandbox(
  state: &OpState,
  rule: &str,
  transferables: &[ende_web::JsTransferable],
) -> Result<(), MessagePortError> {
  let rids = transferables
    .iter()
    .flat_map(|transferable| match transferable {
      ende_web::JsTransferable::Resource(_, rid) => vec![*rid],
      ende_web::JsTransferable::MultiResource(_, rids) => rids.clone(),
      ende_web::JsTransferable::ArrayBuffer(_) => Vec::new(),
    });
  for rid in rids {
    let Some(folder) = ende_fs::write_root_folder(state, rid) else {
      continue;
    };
    let refused = |err: JsErrorBox| MessagePortError::Generic(err);
    let folder = folder.map_err(|err| {
      refused(JsErrorBox::new(
        "NotCapable",
        format!(
          "isolate[\"{rule}\"] can't be passed a write root whose folder can't be told: {err}"
        ),
      ))
    })?;
    let Some(host) = state.try_borrow::<SandboxWorkerHost>() else {
      return Err(refused(JsErrorBox::type_error(format!(
        "isolate[\"{rule}\"] can't be passed a write root from here"
      ))));
    };
    host.0.check_write_root(rule, &folder).map_err(refused)?;
  }
  Ok(())
}

/// Fast-path post: takes a pre-serialized buffer directly, bypassing
/// the JsMessageData serde overhead. Only for messages with no transferables.
#[op2]
fn op_host_post_message_raw(
  state: &mut OpState,
  #[scoped] id: WorkerId,
  #[buffer(detach)] data: JsBuffer,
) -> Result<(), MessagePortError> {
  if let Some(worker_thread) = state.borrow::<WorkersTable>().get(&id) {
    let worker_handle = worker_thread.worker_handle.clone();
    let detached = DetachedBuffer::from_v8slice(data.into_parts());
    if let Some(tx) = &*worker_handle.port.tx.borrow() {
      tx.send((detached, vec![])).ok();
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;
  use std::time::Duration;

  use super::recv_blocking;

  #[test]
  fn recv_blocking_waits_for_a_message() {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<u32>();
    let rx = RefCell::new(rx);
    let sender = std::thread::spawn(move || {
      std::thread::sleep(Duration::from_millis(50));
      tx.send(1).unwrap();
    });
    assert_eq!(recv_blocking(&rx), Some(1));
    sender.join().unwrap();
    // Every sender is gone.
    assert_eq!(recv_blocking(&rx), None);
  }

  #[test]
  fn recv_blocking_returns_with_the_tasks_budget_spent() {
    // Called from an op, it runs inside the event loop's task, whose tokio
    // budget may be spent: polled as that task, the channel would then
    // answer `Pending` and wake at once, forever, since the task can't
    // yield to get a new budget while this blocks.
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
      let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
      runtime.block_on(async {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<u32>();
        let rx = RefCell::new(rx);
        for i in 0..1000 {
          tx.send(i).unwrap();
        }
        let mut received = 0;
        while tokio::task::coop::has_budget_remaining() {
          let next = rx.borrow_mut().try_recv();
          assert!(next.is_ok());
          tokio::task::coop::consume_budget().await;
          received += 1;
        }
        let _ = done.send((received, recv_blocking(&rx)));
      });
    });
    let (received, next) = result
      .recv_timeout(Duration::from_secs(10))
      .expect("recv_blocking spun with the budget spent");
    assert_eq!(next, Some(received));
  }
}
