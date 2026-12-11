// Copyright 2018-2026 the Deno authors. MIT license.

// Remove Intl.v8BreakIterator because it is a non-standard API.
delete Intl.v8BreakIterator;

const internalConsole = core.loadExtScript("ext:ende_web/01_console.js");
import { core, internals, primordials } from "ext:core/mod.js";
const ops = core.ops;
import {
  op_bootstrap_args,
  op_bootstrap_is_from_unconfigured_runtime,
  op_bootstrap_no_color,
  op_bootstrap_pid,
  op_bootstrap_stderr_no_color,
  op_bootstrap_stdout_no_color,
  op_get_ext_import_meta_proto,
  op_internal_log,
  op_main_module,
  op_ppid,
  op_proto_get_attempted,
  op_proto_set_attempted,
  op_set_format_exception_callback,
  op_snapshot_options,
  op_worker_close,
  op_worker_get_type,
  op_worker_maybe_wait_for_debugger,
  op_worker_post_message,
  op_worker_post_message_raw,
  op_worker_recv_message,
  op_worker_recv_message_sync,
  op_worker_sync_fetch,
} from "ext:core/ops";
const {
  ArrayPrototypeFilter,
  ArrayPrototypeIncludes,
  ArrayPrototypeMap,
  Error,
  ErrorPrototype,
  FunctionPrototypeBind,
  ObjectDefineProperties,
  ObjectDefineProperty,
  ObjectFreeze,
  ObjectGetOwnPropertyDescriptors,
  ObjectHasOwn,
  ObjectIsExtensible,
  ObjectKeys,
  ObjectPreventExtensions,
  ObjectPrototype,
  ObjectPrototypeIsPrototypeOf,
  Promise,
  PromisePrototypeThen,
  PromiseResolve,
  queueMicrotask,
  ReflectOwnKeys,
  StringPrototypePadEnd,
  Symbol,
  SymbolDispose,
  SymbolIterator,
  TypeError,
} = primordials;

function getSafeOwnPropertyDescriptors(object) {
  const descriptors = ObjectGetOwnPropertyDescriptors(object);
  const safeDescriptors = { __proto__: null };
  const keys = ReflectOwnKeys(descriptors);
  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    safeDescriptors[key] = { __proto__: null, ...descriptors[key] };
  }
  return safeDescriptors;
}

const {
  isNativeError,
} = core;
// Ende.serve (00_serve.ts) chains through 23_request/23_response/22_body
// into the 208 KB web-streams polyfill. Only loaded if `ende serve` / a
// declarative server export is actually used.
let _serveMod;
const lazyServeMod = () =>
  _serveMod ??
    (_serveMod = core.loadExtScript("ext:ende_http/00_serve.ts"));
const event = core.loadExtScript("ext:ende_web/02_event.js");
const location = core.loadExtScript("ext:ende_web/12_location.js");
const version = core.loadExtScript("ext:runtime/01_version.ts");
const os = core.loadExtScript("ext:ende_os/30_os.js");
const {
  getConsoleInspectOptions,
  getDefaultInspectOptions,
  getStderrNoColor,
  inspectArgs,
  quoteString,
  setNoColorFns,
} = core.loadExtScript("ext:ende_web/01_console.js");
const performance = core.loadExtScript("ext:ende_web/15_performance.js");
const url = core.loadExtScript("ext:ende_web/00_url.js");
// 26_fetch pulls 22_body -> 06_streams (208 KB). The only thing 99_main
// needs from it at bootstrap is the wasm-streaming callback registration -
// wrap that so the actual module loads on first WebAssembly streaming use.
let _fetchMod;
const lazyFetchMod = () =>
  _fetchMod ??
    (_fetchMod = core.loadExtScript("ext:ende_fetch/26_fetch.js"));
const messagePort = core.loadExtScript("ext:ende_web/13_message_port.js");
import {
  endeNs,
  endeNsUnstableById,
  unstableIds,
} from "ext:runtime/90_ende_ns.js";
const { errors } = core.loadExtScript("ext:runtime/01_errors.js");
const webidl = core.loadExtScript("ext:ende_webidl/00_webidl.js");
const {
  DOMException,
  QuotaExceededError,
} = core.loadExtScript("ext:ende_web/01_dom_exception.js");
import {
  assertGlobalReceiver,
  globalOperation,
  readonlyGlobalAttribute,
  registerCryptoBrand,
  replaceableGlobalAttribute,
  unstableForWindowOrWorkerGlobalScope,
  windowOrWorkerGlobalScope,
} from "ext:runtime/98_global_scope_shared.js";
import {
  mainRuntimeGlobalProperties,
  memoizeLazy,
} from "ext:runtime/98_global_scope_window.js";
import {
  installWorkerGlobalScopeMembers,
  workerRuntimeGlobalProperties,
} from "ext:runtime/98_global_scope_worker.js";
const { SymbolMetadata } = core.loadExtScript("ext:ende_web/00_infra.js");
const globalInterfaces = core.loadExtScript(
  "ext:ende_web/04_global_interfaces.js",
);
// Telemetry (~2000 LOC, ~70 KB of bytecode + V8 heap) is only needed when an
// OTEL config flag is set, but it was being loaded unconditionally at snapshot
// build time. Skip the load on the cold-start path; only enter the module
// when the bootstrap config actually asks for telemetry.
//
// Layout of `otelConfig` (see OtelConfig::as_v8 in ext/telemetry/lib.rs):
//   [0]  tracing_enabled (0/1)
//   [1]  metrics_enabled (0/1)
//   [2]  console mode (OtelConsoleConfig: 0 = Ignore, 1 = Capture, 2 = Replace)
//   [3..] zero or more propagator ids; if no propagator is configured the
//         array ends at length 3.
function bootstrapOtel(otelConfig) {
  if (
    otelConfig[0] === 0 &&
    otelConfig[1] === 0 &&
    otelConfig[2] === 0 &&
    otelConfig.length <= 3
  ) {
    return;
  }
  const { bootstrap } = core.loadExtScript("ext:ende_telemetry/telemetry.ts");
  bootstrap(otelConfig);
}

// deno-lint-ignore ende-internal/prefer-primordials
if (Symbol.metadata) {
  throw "V8 supports Symbol.metadata now, no need to shim it";
}

ObjectDefineProperties(Symbol, {
  dispose: {
    __proto__: null,
    value: SymbolDispose,
    enumerable: false,
    writable: false,
    configurable: false,
  },
  metadata: {
    __proto__: null,
    value: SymbolMetadata,
    enumerable: false,
    writable: false,
    configurable: false,
  },
});

internals.isFromUnconfiguredRuntime = op_bootstrap_is_from_unconfigured_runtime;

// https://docs.rs/log/latest/log/enum.Level.html
const LOG_LEVELS = {
  error: 1,
  warn: 2,
  info: 3,
  debug: 4,
  trace: 5,
};

op_get_ext_import_meta_proto().log = function internalLog(levelStr, ...args) {
  const level = LOG_LEVELS[levelStr];
  const message = inspectArgs(
    args,
    getConsoleInspectOptions(getStderrNoColor()),
  );
  op_internal_log(this.url, level, message);
};

// Equivalent of import.meta.log for use in lazy-loaded (IIFE) scripts that
// lack access to import.meta.
internals.log = function internalLog(levelStr, ...args) {
  const level = LOG_LEVELS[levelStr];
  const message = inspectArgs(
    args,
    getConsoleInspectOptions(getStderrNoColor()),
  );
  op_internal_log("ext:runtime", level, message);
};

let windowIsClosing = false;
let globalThis_;

function windowClose() {
  if (!windowIsClosing) {
    windowIsClosing = true;
    // Push a macrotask to exit after a promise resolve.
    // This is not perfect, but should be fine for first pass.
    PromisePrototypeThen(
      PromiseResolve(),
      () =>
        core.createSystemTimer(
          () => {
            // This should be fine, since only Window/MainWorker has .close()
            os.exit(0);
          },
          0,
          true,
        ),
    );
  }
}

function workerClose() {
  if (isClosing) {
    return;
  }

  isClosing = true;
  op_worker_close();
}

// DedicatedWorkerGlobalScope's close(). Like its other operations, it
// requires the global object as receiver.
function close() {
  assertGlobalReceiver(this);
  workerClose();
}

function postMessage(message, transferOrOptions = undefined) {
  assertGlobalReceiver(this);
  const prefix =
    "Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope'";
  webidl.requiredArguments(arguments.length, 1, prefix);
  // Fast path: no transferables
  if (
    transferOrOptions === undefined ||
    transferOrOptions === null ||
    (arguments.length <= 1)
  ) {
    op_worker_post_message_raw(
      messagePort.serializeMessageData(message, (err) => {
        throw new DOMException(err, "DataCloneError");
      }),
    );
    return;
  }
  message = webidl.converters.any(message);
  let options;
  if (
    webidl.type(transferOrOptions) === "Object" &&
    transferOrOptions !== undefined &&
    transferOrOptions[SymbolIterator] !== undefined
  ) {
    const transfer = webidl.converters["sequence<object>"](
      transferOrOptions,
      prefix,
      "Argument 2",
    );
    options = { transfer };
  } else {
    options = webidl.converters.StructuredSerializeOptions(
      transferOrOptions,
      prefix,
      "Argument 2",
    );
  }
  const { transfer } = options;
  const data = messagePort.serializeJsMessageData(message, transfer);
  op_worker_post_message(data);
}

let isClosing = false;
let globalDispatchEvent;
let closeOnIdle;

function hasMessageEventListener() {
  // the function name is kind of a misnomer, but we want to behave
  // as if we have message event listeners if a message port is explicitly
  // refed (and the inverse as well)
  return (event.listenerCount(globalThis, "message") > 0 &&
    !globalThis[messagePort.unrefParentPort]) ||
    messagePort.refedMessagePortsCount > 0;
}

function dispatchWorkerMessage(data) {
  let message, transferables;
  try {
    const v = messagePort.deserializeJsMessageData(data);
    message = v[0];
    transferables = v[1];
  } catch (err) {
    const errorEvent = new event.MessageEvent("messageerror", {
      cancelable: false,
      data: err,
    });
    event.setIsTrusted(errorEvent, true);
    globalDispatchEvent(errorEvent);
    return;
  }

  const msgEvent = new event.MessageEvent("message", {
    cancelable: false,
    data: message,
    // Skip the transferables filter for the common no-transferables case.
    // Passing `undefined` lets the MessageEvent constructor take its cheap
    // `ports == null` branch (a single frozen empty array, no iterator
    // validation) instead of allocating a filtered array per message.
    ports: transferables.length === 0 ? undefined : ArrayPrototypeFilter(
      transferables,
      (t) => ObjectPrototypeIsPrototypeOf(messagePort.MessagePortPrototype, t),
    ),
  });
  event.setIsTrusted(msgEvent, true);

  try {
    globalDispatchEvent(msgEvent);
  } catch (e) {
    const errorEvent = new event.ErrorEvent("error", {
      cancelable: true,
      message: e.message,
      lineno: e.lineNumber ? e.lineNumber + 1 : undefined,
      colno: e.columnNumber ? e.columnNumber + 1 : undefined,
      filename: e.fileName,
      error: e,
    });

    event.setIsTrusted(errorEvent, true);
    globalDispatchEvent(errorEvent);
    if (!errorEvent.defaultPrevented) {
      throw e;
    }
  }
}

async function pollForMessages() {
  if (!globalDispatchEvent) {
    globalDispatchEvent = FunctionPrototypeBind(
      globalThis.dispatchEvent,
      globalThis,
    );
  }
  while (!isClosing) {
    const recvMessage = op_worker_recv_message();
    // When the worker closes on idle, unref() the op promise to prevent it
    // from keeping the event loop alive. This avoids the need to explicitly
    // call self.close() or worker.terminate().
    if (closeOnIdle) {
      core.unrefOpPromise(recvMessage);
    }
    const data = await recvMessage;
    if (data === null) break;
    op_worker_maybe_wait_for_debugger();
    dispatchWorkerMessage(data);
    // Drain messages already queued on the host side instead of taking the
    // async op + Promise path for each. The whole burst is processed within
    // this event-loop turn; the batch limit prevents starving the event loop
    // under a sustained flood.
    for (let i = 0; i < 1000 && !isClosing; i++) {
      const syncData = op_worker_recv_message_sync();
      if (syncData === null) break;
      // Each message dispatch is its own task. Yield a microtask before
      // delivering this already-dequeued message so a handler that re-armed
      // itself in a microtask after the previous dispatch (e.g. reassigning
      // `onmessage` inside a `.then`) is installed first -- otherwise the
      // message reaches the stale handler and is lost. A synchronous
      // checkpoint can't help: V8 won't run microtasks reentrantly while we
      // are already inside one.
      await new Promise((resolve) => queueMicrotask(() => resolve()));
      if (isClosing) break;
      op_worker_maybe_wait_for_debugger();
      dispatchWorkerMessage(syncData);
    }
  }
}

let loadedMainWorkerScript = false;

function importScripts(...urls) {
  if (op_worker_get_type() !== "classic") {
    throw new TypeError("Cannot import scripts in a module worker");
  }

  const baseUrl = location.getLocationHref();
  const parsedUrls = ArrayPrototypeMap(urls, (scriptUrl) => {
    try {
      return new url.URL(scriptUrl, baseUrl ?? undefined).href;
    } catch {
      throw new DOMException(
        `Failed to parse URL: ${scriptUrl}`,
        "SyntaxError",
      );
    }
  });

  // A classic worker's main script has looser MIME type checks than any
  // imported scripts, so we use `loadedMainWorkerScript` to distinguish them.
  // TODO(andreubotella) Refactor worker creation so the main script isn't
  // loaded with `importScripts()`.
  const scripts = op_worker_sync_fetch(
    parsedUrls,
    !loadedMainWorkerScript,
  );
  loadedMainWorkerScript = true;

  for (let i = 0; i < scripts.length; ++i) {
    const { url, script } = scripts[i];
    const err = core.evalContext(script, url)[1];
    if (err !== null) {
      throw err.thrown;
    }
  }
}

const opArgs = memoizeLazy(() => op_bootstrap_args());
const opPid = memoizeLazy(() => op_bootstrap_pid());
setNoColorFns(
  () => op_bootstrap_stdout_no_color(),
  () => op_bootstrap_stderr_no_color(),
);

function formatException(error) {
  if (
    isNativeError(error) ||
    ObjectPrototypeIsPrototypeOf(ErrorPrototype, error)
  ) {
    return null;
  } else if (typeof error == "string") {
    return `Uncaught ${
      inspectArgs([quoteString(error, getDefaultInspectOptions())], {
        colors: !getStderrNoColor(),
      })
    }`;
  } else {
    return `Uncaught ${inspectArgs([error], { colors: !getStderrNoColor() })}`;
  }
}

core.registerErrorClass("NotFound", errors.NotFound);
core.registerErrorClass("ConnectionRefused", errors.ConnectionRefused);
core.registerErrorClass("ConnectionReset", errors.ConnectionReset);
core.registerErrorClass("ConnectionAborted", errors.ConnectionAborted);
core.registerErrorClass("NotConnected", errors.NotConnected);
core.registerErrorClass("AddrInUse", errors.AddrInUse);
core.registerErrorClass("AddrNotAvailable", errors.AddrNotAvailable);
core.registerErrorClass("BrokenPipe", errors.BrokenPipe);
core.registerErrorClass("PermissionDenied", errors.PermissionDenied);
core.registerErrorClass("AlreadyExists", errors.AlreadyExists);
core.registerErrorClass("InvalidData", errors.InvalidData);
core.registerErrorClass("TimedOut", errors.TimedOut);
core.registerErrorClass("WouldBlock", errors.WouldBlock);
core.registerErrorClass("WriteZero", errors.WriteZero);
core.registerErrorClass("UnexpectedEof", errors.UnexpectedEof);
core.registerErrorClass("Http", errors.Http);
core.registerErrorClass("Busy", errors.Busy);
core.registerErrorClass("NotSupported", errors.NotSupported);
core.registerErrorClass("FilesystemLoop", errors.FilesystemLoop);
core.registerErrorClass("IsADirectory", errors.IsADirectory);
core.registerErrorClass("NetworkUnreachable", errors.NetworkUnreachable);
core.registerErrorClass("NotADirectory", errors.NotADirectory);
core.registerErrorClass("PathEscape", errors.PathEscape);
core.registerErrorBuilder(
  "DOMExceptionOperationError",
  function DOMExceptionOperationError(msg) {
    return new DOMException(msg, "OperationError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionQuotaExceededError",
  function DOMExceptionQuotaExceededError(msg) {
    return new QuotaExceededError(msg);
  },
);
core.registerErrorBuilder(
  "DOMExceptionNotSupportedError",
  function DOMExceptionNotSupportedError(msg) {
    return new DOMException(msg, "NotSupportedError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionNetworkError",
  function DOMExceptionNetworkError(msg) {
    return new DOMException(msg, "NetworkError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionAbortError",
  function DOMExceptionAbortError(msg) {
    return new DOMException(msg, "AbortError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionInvalidCharacterError",
  function DOMExceptionInvalidCharacterError(msg) {
    return new DOMException(msg, "InvalidCharacterError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionDataError",
  function DOMExceptionDataError(msg) {
    return new DOMException(msg, "DataError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionInvalidStateError",
  function DOMExceptionInvalidStateError(msg) {
    return new DOMException(msg, "InvalidStateError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionSyntaxError",
  function DOMExceptionSyntaxError(msg) {
    return new DOMException(msg, "SyntaxError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionIndexSizeError",
  function DOMExceptionIndexSizeError(msg) {
    return new DOMException(msg, "IndexSizeError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionTypeMismatchError",
  function DOMExceptionTypeMismatchError(msg) {
    return new DOMException(msg, "TypeMismatchError");
  },
);
core.registerErrorBuilder(
  "DOMExceptionInvalidAccessError",
  function DOMExceptionInvalidAccessError(msg) {
    return new DOMException(msg, "InvalidAccessError");
  },
);

function runtimeStart(
  endeVersion,
  v8Version,
  tsVersion,
  target,
) {
  core.setWasmStreamingCallback(function wasmStreamingCallback(source, rid) {
    const handleWasmStreaming = lazyFetchMod().handleWasmStreaming;
    return handleWasmStreaming(source, rid);
  });
  core.setReportExceptionCallback(event.reportException);
  op_set_format_exception_callback(formatException);
  version.setVersions(
    endeVersion,
    v8Version,
    tsVersion,
  );
  core.setBuildInfo(target);
}

core.setUnhandledPromiseRejectionHandler(processUnhandledPromiseRejection);
core.setHandledPromiseRejectionHandler(processRejectionHandled);

// Notification that the core received an unhandled promise rejection that is about to
// terminate the runtime. If we can handle it, attempt to do so.
function processUnhandledPromiseRejection(promise, reason) {
  const rejectionEvent = new event.PromiseRejectionEvent(
    "unhandledrejection",
    {
      cancelable: true,
      promise,
      reason,
    },
  );

  // Note that the handler may throw, causing a recursive "error" event
  globalThis_.dispatchEvent(rejectionEvent);

  // If event was not prevented (or "unhandledrejection" listeners didn't
  // throw) we will let Rust side handle it.
  if (rejectionEvent.defaultPrevented) {
    return true;
  }

  return false;
}

function processRejectionHandled(promise, reason) {
  const rejectionHandledEvent = new event.PromiseRejectionEvent(
    "rejectionhandled",
    { promise, reason },
  );

  // Note that the handler may throw, causing a recursive "error" event
  globalThis_.dispatchEvent(rejectionHandledEvent);
}

function dispatchLoadEvent() {
  globalThis_.dispatchEvent(new event.Event("load"));
}

function dispatchBeforeUnloadEvent() {
  return globalThis_.dispatchEvent(
    new event.Event("beforeunload", { cancelable: true }),
  );
}

function dispatchUnloadEvent() {
  globalThis_.dispatchEvent(new event.Event("unload"));
}

let hasBootstrapped = false;
// Set up global properties shared by main and worker runtime.
core.defineGlobalProperties(globalThis, windowOrWorkerGlobalScope);

// Set up global properties shared by main and worker runtime that are exposed
// by unstable features if those are enabled.
function exposeUnstableFeaturesForWindowOrWorkerGlobalScope(unstableFeatures) {
  const featureIds = ArrayPrototypeMap(
    ObjectKeys(
      unstableForWindowOrWorkerGlobalScope,
    ),
    (k) => k | 0,
  );

  for (let i = 0; i <= featureIds.length; i++) {
    const featureId = featureIds[i];
    if (ArrayPrototypeIncludes(unstableFeatures, featureId)) {
      const props = unstableForWindowOrWorkerGlobalScope[featureId];
      core.defineGlobalProperties(globalThis, { ...props });
    }
  }
}

// NOTE(bartlomieju): remove all the ops that have already been imported using
// "virtual op module" (`ext:core/ops`).
const NOT_IMPORTED_OPS = [
  // Related to `Ende.bench()` API
  "op_bench_now",
  "op_dispatch_bench_event",
  "op_register_bench",
  "op_bench_get_origin",

  // Used in the lint API
  "op_lint_report",
  "op_lint_get_source",
  "op_lint_create_serialized_ast",
  "op_is_cancelled",

  // Related to `Ende.test()` API
  "op_test_event_step_result_failed",
  "op_test_event_step_result_ignored",
  "op_test_event_step_result_ok",
  "op_test_event_step_wait",
  "op_test_op_sanitizer_collect",
  "op_test_op_sanitizer_finish",
  "op_test_op_sanitizer_get_async_message",
  "op_test_op_sanitizer_report",
  "op_restore_test_permissions",
  "op_register_test_step",
  "op_register_test_hook",
  "op_register_test",
  "op_test_get_origin",
  "op_test_event_exit",
  "op_test_isolate_exit",
  "op_pledge_test_permissions",
  "op_test_snapshot_in_update_mode",
  "op_test_snapshot_read",
  "op_test_snapshot_write",
  "op_test_event_snapshot_summary",

  // TODO(bartlomieju): used in various integration tests - figure out a way
  // to not depend on them.
  "op_set_exit_code",

  // Related to `Ende.desktop` API (ende compile --desktop)
  "BrowserWindow",
  "Dock",
  "Tray",
  "Notification",
  // Not `op_desktop_apply_patch`: staging a patch writes native code for the
  // next launch. Only the desktop auto-update module imports it.
  "op_desktop_exiting_on_error",
  "op_desktop_init",
  "op_desktop_recv_event",
  "op_desktop_resolve_bind_call",
  "op_desktop_reject_bind_call",
  "op_desktop_answer_close_request",
  "op_desktop_alert",
  "op_desktop_alert_async",
  "op_desktop_confirm",
  "op_desktop_prompt",
  "op_desktop_read_clipboard_text",
  "op_desktop_write_clipboard_text",
  "op_desktop_send_error_report",
  "op_desktop_request_notification_permission",
  "op_desktop_query_notification_permission",
  "op_desktop_notifications_supported",
];

// Ops from NOT_IMPORTED_OPS that stay out of worker scope.
//
// The Clipboard API is `partial interface Navigator` in the spec, so the web
// exposes `navigator.clipboard` on Window only; `WorkerNavigator` has no
// clipboard. The desktop init script installs the JS API in the main scope
// for the same reason, so leaving the raw ops reachable in workers would give
// a plain `new Worker(...)` the ability to read whatever the user last copied
// with no matching API and no way to ask for it. The other desktop ops are
// dialogs and notifications: either user-visible or inert.
const WORKER_EXCLUDED_OPS = [
  "op_desktop_read_clipboard_text",
  "op_desktop_write_clipboard_text",
  // Only the main scope's desktop error handler calls it.
  "op_desktop_exiting_on_error",
];

function removeImportedOps(isWorker = false) {
  const allOpNames = ObjectKeys(ops);
  for (let i = 0; i < allOpNames.length; i++) {
    const opName = allOpNames[i];
    if (isWorker && ArrayPrototypeIncludes(WORKER_EXCLUDED_OPS, opName)) {
      delete ops[opName];
      continue;
    }
    if (!ArrayPrototypeIncludes(NOT_IMPORTED_OPS, opName)) {
      delete ops[opName];
    }
  }
}

// `Ende[Ende.internal]` is reachable from user code. Preserve its existing
// internal compatibility surface, but keep extension-loading capabilities on
// the core object imported through `ext:core/mod.js`. Promise hooks also
// fire inside internal module loads, and `compileFunction` has no user-side
// callers, so neither is handed out either.
const userVisibleCoreDescriptors = getSafeOwnPropertyDescriptors(core);
delete userVisibleCoreDescriptors.createLazyLoader;
delete userVisibleCoreDescriptors.loadExtScript;
delete userVisibleCoreDescriptors.setPromiseHooks;
delete userVisibleCoreDescriptors.compileFunction;
// What `core.serialize` and `core.deserialize` move between isolates (a
// transferred ArrayBuffer, a SharedArrayBuffer, a wasm module) waits in a
// store every isolate shares, sandboxes and extensions too. User code gets
// neither the transfer list nor that store (`forStorage`): only the message
// ports carry things between isolates. (Ende only.)
const { serialize, deserialize } = core;
userVisibleCoreDescriptors.serialize.value = (
  value,
  options,
  errorCallback,
) => {
  if (options?.transferredArrayBuffers !== undefined) {
    throw new TypeError("transferredArrayBuffers is internal");
  }
  return serialize(
    value,
    { hostObjects: options?.hostObjects, forStorage: true },
    errorCallback,
  );
};
userVisibleCoreDescriptors.deserialize.value = (buffer, options) => {
  if (options?.transferredArrayBuffers !== undefined) {
    throw new TypeError("transferredArrayBuffers is internal");
  }
  return deserialize(buffer, {
    hostObjects: options?.hostObjects,
    deserializers: options?.deserializers,
    forStorage: true,
  });
};
const userVisibleCore = ObjectFreeze(ObjectDefineProperties(
  { __proto__: null },
  userVisibleCoreDescriptors,
));
// Used by the generated proxy module of an `extension:@scope/name` import.
// Starting an extension's worker only works in the main thread, and only for
// an extension the app declares (op_create_extension_worker).
internals.extensions = core.loadExtScript("ext:runtime/11_workers.js")
  .extensions;
// Used by the generated proxy module of an import of a sandboxed package
// (`isolate` in ende.json); likewise main-thread only
// (op_create_sandbox_worker).
internals.sandboxes = core.loadExtScript("ext:runtime/11_workers.js")
  .sandboxes;

// `Ende[Ende.internal]` is user code's view of `internals`. Internal code
// keeps the object imported from `ext:core/mod.js`, which user code can't
// reach, so what internal code reads there (`log`, `__telemetry`,
// `__inspectorNetwork`, ...) can't be planted or replaced. The view is frozen
// and has only what the tests, the CLI's own scripts (`ende test`, `ende lint`,
// the REPL) and the desktop runtime read through it: `core` and 35 more
// entries. Objects among them (`core`, `extensions`, `sandboxes`, `webidl`)
// are frozen; the rest are functions and symbols. Each entry but `core` is
// a getter on `internals`, so values set later (lazy loads, `ext:cli/40_*.js`)
// and the lazy accessors in 90_ende_ns.js resolve to what internal code set.
// (Ende only.)
const USER_VISIBLE_INTERNALS = [
  // Extension and sandbox proxy modules.
  "extensions",
  "sandboxes",
  "isFromUnconfiguredRuntime",
  // Console, REPL and inspection.
  "Console",
  "cssToAnsi",
  "inspectArgs",
  "parseCss",
  "parseCssColor",
  // Desktop runtime.
  "defineEventHandler",
  "setEventTargetData",
  "webidl",
  "webidlBrand",
  // `ende test`, `ende lint`.
  "flushTestSnapshots",
  "installPlugins",
  "installTestIsolateExitHandler",
  "runPluginsForFile",
  "setTestSanitizeDefaults",
  // Used by tests.
  "buildCaseInsensitiveCommaValueFinder",
  "formatToCronSchedule",
  "getBitmapData",
  "getCachedAbortSignal",
  "getExtraPipeRids",
  "getQuicStreamResourceCount",
  "getTurbocallTarget",
  "kExtraStdio",
  "parseScheduleToString",
  "pathFromURL",
  "readableStreamForRid",
  "resetLegacyAbortWarning",
  "resolverSymbol",
  "resourceForReadableStream",
  "serveHttpOnConnection",
  "serveHttpOnListener",
  "serverNameSymbol",
  "writableStreamForRid",
];
const userVisibleInternalsDescriptors = {
  __proto__: null,
  core: { __proto__: null, value: userVisibleCore, enumerable: true },
};
for (let i = 0; i < USER_VISIBLE_INTERNALS.length; i++) {
  const name = USER_VISIBLE_INTERNALS[i];
  userVisibleInternalsDescriptors[name] = {
    __proto__: null,
    enumerable: true,
    get() {
      return internals[name];
    },
  };
}
const userVisibleInternals = ObjectFreeze(ObjectDefineProperties(
  { __proto__: null },
  userVisibleInternalsDescriptors,
));
const internalSymbol = Symbol("Deno.internal");
// `Ende.test` and its sub-methods are no-ops outside of `ende test`, kept for
// compatibility so they don't error under `ende run`. Mirrors the surface of
// the real `Ende.test` defined in cli/js/40_test.js.
function noopTest() {}
noopTest.ignore = () => {};
noopTest.only = () => {};
noopTest.beforeAll = () => {};
noopTest.beforeEach = () => {};
noopTest.afterEach = () => {};
noopTest.afterAll = () => {};
noopTest.sanitizer = () => {};
const noopTestEach = () => () => {};
noopTest.each = noopTestEach;
noopTest.only.each = noopTestEach;
noopTest.ignore.each = noopTestEach;
// Build finalEndeNs without spreading endeNs: spread invokes every getter,
// including the lazy ones (Ende.serve / Ende.run / etc.) that intentionally
// avoid loading 06_streams / 22_body / 40_process at snapshot time. Use
// ObjectDefineProperties + getOwnPropertyDescriptors to preserve the lazy
// descriptors.
const finalEndeNs = ObjectDefineProperties(
  {
    internal: internalSymbol,
    [internalSymbol]: userVisibleInternals,
    // Ende.test, Ende.bench, Ende.lint are noops here, but kept for
    // compatibility; so that they don't cause errors when used outside of
    // `ende test`/`ende bench`/`ende lint` contexts.
    test: noopTest,
    bench: () => {},
    lint: {
      runPlugin: () => {
        throw new Error(
          "`Ende.lint.runPlugin` is only available in `ende test` subcommand.",
        );
      },
    },
  },
  getSafeOwnPropertyDescriptors(endeNs),
);

ObjectDefineProperties(finalEndeNs, {
  // Neither the symbol nor the view can be swapped out. (Ende only.)
  internal: { __proto__: null, writable: false, configurable: false },
  [internalSymbol]: { __proto__: null, writable: false, configurable: false },
  pid: core.propGetterOnly(opPid),
  // `ppid` should not be memoized.
  // https://github.com/denoland/deno/issues/23004
  ppid: core.propGetterOnly(() => op_ppid()),
  noColor: core.propGetterOnly(() => op_bootstrap_no_color()),
  args: core.propGetterOnly(opArgs),
  mainModule: core.propGetterOnly(() => op_main_module()),
  exitCode: {
    __proto__: null,
    get() {
      return os.getExitCode();
    },
    set(value) {
      os.setExitCode(value);
    },
  },
});

// Setup the `Ende` global - this overrides the bare core namespace object
// (`{ core }`) that ende_core installed on `globalThis.Ende` during bootstrap.
// `Deno` is a permanent alias: the very same object, so `Deno === Ende` and
// anything added to one later (unstable APIs, test harness hooks) is visible
// on both. `Ende` can't be redefined or deleted: extension and sandbox proxy
// modules and the test runner read `Ende[Ende.internal]` through it after
// user code has run. `Deno` stays configurable, as upstream, so code can
// still delete it. (Ende only.)
function installEndeNamespace(ns) {
  ObjectDefineProperty(globalThis, "Ende", {
    __proto__: null,
    ...core.propReadOnly(ns),
    configurable: false,
  });
  ObjectDefineProperty(globalThis, "Deno", core.propReadOnly(ns));
}

const {
  tsVersion,
  v8Version,
  target,
  snapshotting,
} = op_snapshot_options();

const executionModes = {
  none: 0,
  worker: 1,
  run: 2,
  repl: 3,
  eval: 4,
  test: 5,
  bench: 6,
  serve: 7,
};

let protoSetRecorded = false;
let protoGetRecorded = false;

// By default Ende disables the `Object.prototype.__proto__` accessor for
// security reasons (it enables prototype pollution), see
// https://tc39.es/ecma262/#sec-get-object.prototype.__proto__
//
// Historically this was done with `delete Object.prototype.__proto__`, which
// makes `obj.__proto__` reads return `undefined` and writes silently create a
// useless own property. Making the accessor *throw* instead would surface those
// silent bugs, but it broke real packages such as Playwright (see
// denoland/deno#34730 / #34772), so we keep the silent behavior.
//
// Instead of deleting we install an accessor that reproduces the deleted
// semantics exactly (read -> `undefined`, write -> own data property, prototype
// unchanged) but additionally records the first read and the first write. When
// the program later crashes, the uncaught-error formatter (runtime/fmt_errors.rs)
// reads those flags and suggests `--unstable-unsafe-proto`. A write surfaces
// downstream so any later crash triggers the nudge; a read crashes at the
// access site, so the formatter additionally requires `__proto__` on the
// failing line before nudging. The `__proto__` key in object literals (e.g.
// `{ __proto__: null }`) is separate syntax and is unaffected.
function disableProtoAccessor() {
  ObjectDefineProperty(ObjectPrototype, "__proto__", {
    __proto__: null,
    configurable: true,
    enumerable: false,
    // Distinct getter/setter function objects: the native accessor uses
    // separate functions and WPT asserts accessor get/set are unique.
    get: function __proto__() {
      if (!protoGetRecorded) {
        protoGetRecorded = true;
        op_proto_get_attempted();
      }
      return undefined;
    },
    set: function __proto__(value) {
      if (!protoSetRecorded) {
        protoSetRecorded = true;
        op_proto_set_attempted();
      }
      // Reproduce the previous `delete` behavior: a bare assignment created a
      // normal own data property. Skip non-extensible receivers, where that
      // assignment was a silent no-op in sloppy mode (and a throw in strict
      // mode); keeping it silent here matches the "stay silent" goal above.
      if (ObjectIsExtensible(this)) {
        ObjectDefineProperty(this, "__proto__", {
          __proto__: null,
          value,
          writable: true,
          enumerable: true,
          configurable: true,
        });
      }
    },
  });
}

function bootstrapMainRuntime(runtimeOptions, warmup = false) {
  if (!warmup) {
    if (hasBootstrapped) {
      throw new Error("Worker runtime already bootstrapped");
    }
    const {
      0: endeVersion,
      1: location_,
      2: unstableFeatures,
      5: mode,
      6: servePort,
      7: serveHost,
      8: serveIsMain,
      9: serveWorkerCountOrIndex,
      10: otelConfig,
      12: standalone,
      13: autoServe,
      14: disableOffscreenCanvas,
    } = runtimeOptions;

    endeNs.build.standalone = standalone;

    let serveIsMain_ = serveIsMain;
    let serveWorkerCountOrIndex_ = serveWorkerCountOrIndex;
    if (autoServe) {
      serveIsMain_ = true;
      serveWorkerCountOrIndex_ = 0;
    }

    if (mode === executionModes.serve || autoServe) {
      const hasMultipleThreads = serveIsMain_
        ? serveWorkerCountOrIndex_ > 0 // count > 0
        : true;
      if (hasMultipleThreads) {
        const serveLogIndex = serveIsMain_ ? 0 : (serveWorkerCountOrIndex_ + 1);
        const base = `serve-worker-${serveLogIndex}`;
        // 15 = "serve-worker-nn".length, assuming
        // serveWorkerCount < 100
        const prefix = `[${StringPrototypePadEnd(base, 15, " ")}]`;
        // deno-lint-ignore no-global-assign
        console = new internalConsole.Console((msg, level) =>
          core.print(`${prefix} ` + msg, level > 1)
        );
      }
    }

    if (mode === executionModes.run || mode === executionModes.serve) {
      let serve = undefined;
      core.addMainModuleHandler((main) => {
        if (ObjectHasOwn(main, "default")) {
          const dflt = main.default;
          // `registerDeclarativeServer` returns immediately unless the default
          // export has an own `fetch`, but merely reaching that check loads
          // 00_serve.ts -> 23_request/23_response/22_body -> the web-streams
          // polyfill: ~430 KB across 11 modules. Every CommonJS entry point
          // surfaces `module.exports` as `default`, and plenty of ESM ones
          // have an unrelated `export default`, so that graph was being
          // compiled for programs that will never serve anything. Hoist the
          // guard here. `dflt == null` still calls through, so the TypeError
          // `Object.hasOwn(null, ...)` raises under `ende serve` is unchanged.
          if (dflt == null || ObjectHasOwn(dflt, "fetch")) {
            try {
              serve = lazyServeMod().registerDeclarativeServer(dflt);
            } catch (e) {
              if (mode === executionModes.serve || autoServe) {
                throw e;
              }
            }
          }
        }

        if (mode === executionModes.serve && !serve) {
          if (serveIsMain_) {
            // Only error if main worker
            import.meta.log(
              "error",
              `%cerror: %cende serve requires %cexport default { fetch }%c in the main module, did you mean to run \"ende run\"?`,
              "color: yellow;",
              "color: inherit;",
              "font-weight: bold;",
              "font-weight: normal;",
            );
          }
          return;
        }

        if (serve) {
          if (mode === executionModes.run && !autoServe) {
            import.meta.log(
              "error",
              `%cwarning: %cDetected %cexport default { fetch }%c, did you mean to run \"ende serve\"?`,
              "color: yellow;",
              "color: inherit;",
              "font-weight: bold;",
              "font-weight: normal;",
            );
          }
          if (mode === executionModes.serve || autoServe) {
            serve({
              servePort,
              serveHost,
              workerCountWhenMain: serveIsMain_
                ? serveWorkerCountOrIndex_
                : undefined,
            });
          }
        }
      });
    }

    removeImportedOps();
    // User code reaches `ops` through `Ende[Ende.internal]`. The first lazy
    // load runs the fast-call upgrade (`ensure_fast_ops_upgraded`), which sets
    // every fast op on it; this keeps stripped ops from coming back. Not done
    // at snapshot time: runtimes made from the snapshot add their own ops.
    ObjectPreventExtensions(ops);

    performance.setTimeOrigin();
    registerCryptoBrand();
    globalThis_ = globalThis;

    // Remove bootstrapping data from the global scope. Lazy-loaded IIFE
    // scripts (`ext:.../*.js`) still destructure `__bootstrap` at module
    // body: the Rust `load_ext_script` compiles each one as a function with
    // a `__bootstrap` parameter and passes the snapshot-time view to it, so
    // nothing is put back on `globalThis` (see `libs/core/modules/map/
    // ext_script.rs`).
    delete globalThis.__bootstrap;
    delete globalThis.bootstrap;
    hasBootstrapped = true;

    // If the `--location` flag isn't set, make `globalThis.location` `undefined` and
    // writable, so that they can mock it themselves if they like. If the flag was
    // set, define `globalThis.location`, using the provided value.
    if (location_ == null) {
      mainRuntimeGlobalProperties.location = {
        writable: true,
        configurable: true,
      };
    } else {
      location.setLocationHref(location_);
    }

    // Use defineGlobalProperties so the lazy-loaded descriptors (Storage,
    // ...) get their `lazyNameSym` stamped with the
    // property name. Without this, the setter calls
    // `Object.defineProperty(this, undefined, ...)` which fails because the
    // global `undefined` is non-configurable on `globalThis`.
    core.defineGlobalProperties(globalThis, mainRuntimeGlobalProperties);
    ObjectDefineProperties(globalThis, {
      close: core.propWritable(
        globalOperation("close", 0, false, () => windowClose),
      ),
      closed: readonlyGlobalAttribute("closed", () => windowIsClosing),
    });
    if (disableOffscreenCanvas) {
      delete globalThis.OffscreenCanvas;
    }
    exposeUnstableFeaturesForWindowOrWorkerGlobalScope(unstableFeatures);
    globalInterfaces.installGlobalPrototype(globalInterfaces.Window);

    bootstrapOtel(otelConfig);

    // Wrap the console unconditionally (like the worker bootstrap does)
    // rather than only under --inspect*: the inspector can also be
    // activated later at runtime (SIGUSR1), and
    // without the wrap those sessions never receive
    // Runtime.consoleAPICalled events.
    core.wrapConsole(globalThis.console, core.v8Console);

    event.defineEventHandler(globalThis, "error");
    event.defineEventHandler(globalThis, "load");
    event.defineEventHandler(globalThis, "beforeunload");
    event.defineEventHandler(globalThis, "unload");

    runtimeStart(
      endeVersion,
      v8Version,
      tsVersion,
      target,
    );

    for (let i = 0; i <= unstableFeatures.length; i++) {
      const id = unstableFeatures[i];
      const unstable = endeNsUnstableById[id];
      if (unstable) {
        ObjectDefineProperties(
          finalEndeNs,
          getSafeOwnPropertyDescriptors(unstable),
        );
      }
    }

    if (!ArrayPrototypeIncludes(unstableFeatures, unstableIds.unsafeProto)) {
      disableProtoAccessor();
    }

    installEndeNamespace(finalEndeNs);
  } else {
    // Warmup
  }
}

function bootstrapWorkerRuntime(
  runtimeOptions,
  name,
  internalName,
  _workerId,
  _workerType,
  _maybeWorkerMetadata,
  warmup = false,
) {
  if (!warmup) {
    if (hasBootstrapped) {
      throw new Error("Worker runtime already bootstrapped");
    }
    const {
      0: endeVersion,
      1: location_,
      2: unstableFeatures,
      4: enableTestingFeaturesFlag,
      10: otelConfig,
      12: standalone,
      14: disableOffscreenCanvas,
      15: labelledWorker,
    } = runtimeOptions;

    endeNs.build.standalone = standalone;

    closeOnIdle = runtimeOptions[11];

    removeImportedOps(true);
    // See bootstrapMainRuntime.
    ObjectPreventExtensions(ops);

    performance.setTimeOrigin();
    registerCryptoBrand();
    globalThis_ = globalThis;

    // Remove bootstrapping data from the global scope. Lazy-loaded IIFE
    // scripts (`ext:.../*.js`) still destructure `__bootstrap` at module
    // body: the Rust `load_ext_script` compiles each one as a function with
    // a `__bootstrap` parameter and passes the snapshot-time view to it, so
    // nothing is put back on `globalThis` (see `libs/core/modules/map/
    // ext_script.rs`).
    delete globalThis.__bootstrap;
    delete globalThis.bootstrap;
    hasBootstrapped = true;

    ObjectDefineProperties(globalThis, workerRuntimeGlobalProperties);
    ObjectDefineProperties(globalThis, {
      // (Ende only.) DedicatedWorkerGlobalScope's [Replaceable] `name`, the
      // Worker's `name` option. DedicatedWorkerGlobalScope is [Global], so
      // its members are on the global object itself.
      name: replaceableGlobalAttribute("name", () => name),
      close: core.propWritable(close),
      postMessage: core.propWritable(postMessage),
    });
    if (disableOffscreenCanvas) {
      delete globalThis.OffscreenCanvas;
    }
    // An extension's or a sandbox's worker shares no origin storage or
    // channels with the app (Ende only; its Rust side has none either).
    if (labelledWorker) {
      delete globalThis.caches;
      delete globalThis.CacheStorage;
      delete globalThis.Cache;
      delete globalThis.BroadcastChannel;
    }
    if (enableTestingFeaturesFlag) {
      ObjectDefineProperty(
        globalThis,
        "importScripts",
        core.propWritable(
          globalOperation("importScripts", 0, false, () => importScripts),
        ),
      );
    }
    installWorkerGlobalScopeMembers();
    exposeUnstableFeaturesForWindowOrWorkerGlobalScope(unstableFeatures);
    globalInterfaces.installGlobalPrototype(
      globalInterfaces.DedicatedWorkerGlobalScope,
    );

    bootstrapOtel(otelConfig);

    core.wrapConsole(globalThis.console, core.v8Console);

    // DedicatedWorkerGlobalScope includes MessageEventTarget.
    event.defineEventHandler(globalThis, "message");
    event.defineEventHandler(globalThis, "messageerror");

    // `Ende.exit()` closes the worker using the internal worker close
    // operation. Setting an exit code using an op in worker context is a no-op.
    os.setExitHandler((_exitCode) => {
      workerClose();
    });

    runtimeStart(
      endeVersion,
      v8Version,
      tsVersion,
      target,
      internalName ?? name,
    );

    location.setLocationHref(location_);

    globalThis.pollForMessages = pollForMessages;
    globalThis.hasMessageEventListener = hasMessageEventListener;

    for (let i = 0; i <= unstableFeatures.length; i++) {
      const id = unstableFeatures[i];
      const unstable = endeNsUnstableById[id];
      if (unstable) {
        ObjectDefineProperties(
          finalEndeNs,
          getSafeOwnPropertyDescriptors(unstable),
        );
      }
    }

    // Not available in workers
    delete finalEndeNs.mainModule;

    if (!ArrayPrototypeIncludes(unstableFeatures, unstableIds.unsafeProto)) {
      disableProtoAccessor();
    }

    installEndeNamespace(finalEndeNs);
  } else {
    // Warmup
    return;
  }
}

globalThis.bootstrap = {
  mainRuntime: bootstrapMainRuntime,
  workerRuntime: bootstrapWorkerRuntime,
  dispatchLoadEvent,
  dispatchUnloadEvent,
  dispatchBeforeUnloadEvent,
};

event.setEventTargetData(globalThis);
event.saveGlobalThisReference(globalThis);
event.defineEventHandler(globalThis, "unhandledrejection");
event.defineEventHandler(globalThis, "rejectionhandled");

// Nothing listens to this, but it warms up the code paths for event dispatch
(new event.EventTarget()).dispatchEvent(new event.Event("warmup"));

// (Ende only.) Only while building the snapshot: without one (the `hmr`
// feature) this runs in every new isolate, where it would also delete the ops
// of extensions added after the runtime, such as the type checker's. The
// bootstrap functions remove the imported ops for scripts and workers anyway.
if (snapshotting) {
  removeImportedOps();
}

// Run the warmup path through the runtime/worker bootstrap functions
bootstrapMainRuntime(undefined, true);
bootstrapWorkerRuntime(
  undefined,
  undefined,
  undefined,
  undefined,
  undefined,
  undefined,
  true,
);
