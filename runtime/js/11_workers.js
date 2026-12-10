// Copyright 2018-2026 the Deno authors. MIT license.

(function () {
const { core, primordials } = __bootstrap;
const {
  op_create_extension_worker,
  op_create_sandbox_worker,
  op_create_worker,
  op_sandbox_function_origin,
  op_sandbox_own_names,
  op_host_post_message,
  op_host_post_message_raw,
  op_host_recv_ctrl,
  op_host_recv_message,
  op_host_recv_message_blocking,
  op_host_recv_message_sync,
  op_host_terminate_worker,
} = core.ops;
const {
  ArrayIsArray,
  DataViewPrototypeGetBuffer,
  ArrayPrototypeFilter,
  ArrayPrototypeIncludes,
  ArrayPrototypeJoin,
  ArrayPrototypePush,
  Error,
  ErrorPrototype,
  EvalError,
  FunctionPrototype,
  FunctionPrototypeToString,
  Map,
  MapPrototypeDelete,
  MapPrototypeForEach,
  MapPrototypeGet,
  MapPrototypeSet,
  NumberIsSafeInteger,
  ObjectGetOwnPropertyDescriptor,
  ObjectGetOwnPropertyNames,
  ObjectGetPrototypeOf,
  ObjectHasOwn,
  ObjectKeys,
  ObjectPrototype,
  ObjectValues,
  PromiseReject,
  RangeError,
  ReferenceError,
  ReflectApply,
  ReflectConstruct,
  ReflectHas,
  RegExpPrototypeTest,
  SafeFinalizationRegistry,
  SafeMap,
  SafeRegExp,
  SafeSet,
  SafeWeakMap,
  SafeWeakRef,
  SafeWeakSet,
  Set,
  SetPrototypeAdd,
  SetPrototypeForEach,
  SetPrototypeHas,
  JSONStringify,
  ObjectDefineProperty,
  ObjectFreeze,
  ObjectPrototypeIsPrototypeOf,
  ObjectSetPrototypeOf,
  Promise,
  PromisePrototypeThen,
  queueMicrotask,
  String,
  StringPrototypeStartsWith,
  Symbol,
  SymbolFor,
  SymbolIterator,
  SymbolToStringTag,
  SyntaxError,
  TypeError,
  TypedArrayPrototypeGetBuffer,
  URIError,
} = primordials;

const EMPTY_OPTIONS = ObjectFreeze(ObjectSetPrototypeOf({}, null));

const webidl = core.loadExtScript("ext:ende_webidl/00_webidl.js");
const { createFilteredInspectProxy } = core.loadExtScript(
  "ext:ende_web/01_console.js",
);
const { URL } = core.loadExtScript("ext:ende_web/00_url.js");
const { getLocationHref } = core.loadExtScript("ext:ende_web/12_location.js");
const { serializePermissions } = core.loadExtScript(
  "ext:runtime/10_permissions.js",
);
const { log } = core.loadExtScript("ext:runtime/06_util.js");
const {
  defineEventHandler,
  ErrorEvent,
  EventTarget,
  MessageEvent,
  setIsTrusted,
} = core.loadExtScript("ext:ende_web/02_event.js");
const {
  deserializeJsMessageData,
  MessagePortPrototype,
  serializeJsMessageData,
  serializeMessageData,
  structuredClone,
} = core.loadExtScript("ext:ende_web/13_message_port.js");
const { DOMException } = core.loadExtScript(
  "ext:ende_web/01_dom_exception.js",
);

function createWorker(
  specifier,
  hasSourceCode,
  sourceCode,
  permissions,
  name,
  workerType,
  closeOnIdle,
) {
  return op_create_worker({
    hasSourceCode,
    name,
    permissions: serializePermissions(permissions),
    sourceCode,
    specifier,
    workerType,
    closeOnIdle,
  });
}

function hostTerminateWorker(id) {
  op_host_terminate_worker(id);
}

function hostPostMessage(id, data) {
  op_host_post_message(id, data);
}

function hostRecvCtrl(id) {
  return op_host_recv_ctrl(id);
}

function hostRecvMessage(id) {
  return op_host_recv_message(id);
}

const privateWorkerRef = Symbol();
// Constructs a `Worker` for a worker that already exists (an extension's),
// instead of creating one from a specifier.
const existingWorkerKey = Symbol("existingWorker");

let warnedDenoOption = false;

class Worker extends EventTarget {
  #id = 0;
  #name = "";
  // For an extension's or a sandbox's worker: called once it closes.
  #onClose = undefined;
  #refCount = 1;
  #messagePromise = undefined;
  #controlPromise = undefined;

  // "RUNNING" | "CLOSED" | "TERMINATED"
  // "TERMINATED" means that any controls or messages received will be
  // discarded. "CLOSED" means that we have received a control
  // indicating that the worker is no longer running, but there might
  // still be messages left to receive.
  #status = "RUNNING";

  constructor(specifier, options = EMPTY_OPTIONS) {
    super();
    if (specifier === existingWorkerKey) {
      this.#id = options.id;
      this.#name = options.name;
      this.#onClose = options.onClose;
      this.#pollControl();
      this.#pollMessages();
      return;
    }
    specifier = String(specifier);
    const {
      ende,
      deno,
      name,
      type = "classic",
    } = options;

    if (deno !== undefined && !warnedDenoOption) {
      warnedDenoOption = true;
      globalThis.console.warn(
        'Warning: The Worker option "deno" is deprecated. Use "ende" instead.',
      );
    }

    if (options.env !== undefined || options.workerData !== undefined) {
      const unsupported = [];
      if (options.env !== undefined) unsupported[unsupported.length] = "env";
      if (options.workerData !== undefined) {
        unsupported[unsupported.length] = "workerData";
      }
      globalThis.console.warn(
        `Warning: ${
          ArrayPrototypeJoin(unsupported, ", ")
        } option(s) are not supported ` +
          "for web Workers and will be ignored.",
      );
    }

    if (type === "node") {
      throw new TypeError(
        'Worker type "node" is not supported in Ende: use type "module" instead.',
      );
    }
    const workerType = webidl.converters["WorkerType"](type);

    if (
      StringPrototypeStartsWith(specifier, "./") ||
      StringPrototypeStartsWith(specifier, "../") ||
      StringPrototypeStartsWith(specifier, "/") || workerType === "classic"
    ) {
      const baseUrl = getLocationHref();
      if (baseUrl != null) {
        specifier = new URL(specifier, baseUrl).href;
      }
    }

    this.#name = name;
    let hasSourceCode, sourceCode;
    if (workerType === "classic") {
      hasSourceCode = true;
      sourceCode = `importScripts(${JSONStringify(specifier)});`;
    } else {
      hasSourceCode = false;
      sourceCode = "";
    }

    const id = createWorker(
      specifier,
      hasSourceCode,
      sourceCode,
      (ende ?? deno)?.permissions,
      this.#name,
      workerType,
      false,
    );
    this.#id = id;
    this.#pollControl();
    this.#pollMessages();
  }

  [privateWorkerRef](ref) {
    if (ref) {
      this.#refCount++;
    } else {
      this.#refCount--;
    }

    if (!ref && this.#refCount == 0) {
      if (this.#controlPromise) {
        core.unrefOpPromise(this.#controlPromise);
      }
      if (this.#messagePromise) {
        core.unrefOpPromise(this.#messagePromise);
      }
    } else if (ref && this.#refCount == 1) {
      if (this.#controlPromise) {
        core.refOpPromise(this.#controlPromise);
      }
      if (this.#messagePromise) {
        core.refOpPromise(this.#messagePromise);
      }
    }
  }

  #handleError(e) {
    const event = new ErrorEvent("error", {
      cancelable: true,
      message: e.message,
      lineno: e.lineNumber ? e.lineNumber : undefined,
      colno: e.columnNumber ? e.columnNumber : undefined,
      filename: e.fileName,
      error: null,
    });

    this.dispatchEvent(event);
    // Don't bubble error event to window for loader errors (`!e.fileName`).
    // TODO(nayeemrmn): It's not correct to use `e.fileName` to detect user
    // errors. It won't be there for non-awaited async ops for example.
    if (e.fileName && !event.defaultPrevented) {
      globalThis.dispatchEvent(event);
    }

    return event.defaultPrevented;
  }

  #pollControl = async () => {
    while (this.#status === "RUNNING") {
      this.#controlPromise = hostRecvCtrl(this.#id);
      if (this.#refCount < 1) {
        core.unrefOpPromise(this.#controlPromise);
      }
      const { 0: type, 1: data } = await this.#controlPromise;

      // If terminate was called then we ignore all messages
      if (this.#status === "TERMINATED") {
        return;
      }

      switch (type) {
        case 1: { // TerminalError
          this.#status = "CLOSED";
        } /* falls through */
        case 2: { // Error
          if (!this.#handleError(data)) {
            throw new Error("Unhandled error in child worker.");
          }
          break;
        }
        case 3: { // Close
          log(`Host got "close" message from worker: ${this.#name}`);
          this.#status = "CLOSED";
          this.#onClose?.();
          return;
        }
        default: {
          throw new Error(`Unknown worker event: "${type}"`);
        }
      }
    }
  };

  #dispatchWorkerMessage(data) {
    let message, transferables;
    try {
      const v = deserializeJsMessageData(data);
      message = v[0];
      transferables = v[1];
    } catch (err) {
      const event = new MessageEvent("messageerror", {
        cancelable: false,
        data: err,
      });
      setIsTrusted(event, true);
      this.dispatchEvent(event);
      return false;
    }
    const event = new MessageEvent("message", {
      cancelable: false,
      data: message,
      // Skip the transferables filter for the common no-transferables case.
      // Passing `undefined` lets the MessageEvent constructor take its cheap
      // `ports == null` branch (a single frozen empty array, no iterator
      // validation) instead of allocating a filtered array per message.
      ports: transferables.length === 0 ? undefined : ArrayPrototypeFilter(
        transferables,
        (t) => ObjectPrototypeIsPrototypeOf(MessagePortPrototype, t),
      ),
    });
    setIsTrusted(event, true);
    this.dispatchEvent(event);
    return true;
  }

  #pollMessages = async () => {
    while (this.#status !== "TERMINATED") {
      this.#messagePromise = hostRecvMessage(this.#id);
      if (this.#refCount < 1) {
        core.unrefOpPromise(this.#messagePromise);
      }
      const data = await this.#messagePromise;
      if (this.#status === "TERMINATED" || data === null) {
        return;
      }
      if (!this.#dispatchWorkerMessage(data)) return;
      // Drain messages already queued on the host side instead of taking the
      // async op + Promise path for each, mirroring the worker global
      // (99_main.js) receive loop. The whole burst is
      // processed within this event-loop turn; the batch limit prevents
      // starving the event loop under a sustained flood.
      for (let i = 0; i < 1000 && this.#status !== "TERMINATED"; i++) {
        const syncData = op_host_recv_message_sync(this.#id);
        if (syncData === null) break;
        // Each message dispatch is its own task. Yield a microtask before
        // delivering this already-dequeued message so a handler that re-armed
        // itself in a microtask after the previous dispatch (e.g. reassigning
        // `onmessage` inside a `.then`, as WPT
        // workers/Worker-structure-message.html does) is installed first --
        // otherwise the message reaches the stale handler and is lost. A
        // synchronous checkpoint can't help here: V8 won't run microtasks
        // reentrantly while we are already inside one.
        await new Promise((resolve) => queueMicrotask(() => resolve()));
        if (this.#status === "TERMINATED") return;
        if (!this.#dispatchWorkerMessage(syncData)) return;
      }
    }
  };

  postMessage(message, transferOrOptions = undefined) {
    const prefix = "Failed to execute 'postMessage' on 'MessagePort'";
    webidl.requiredArguments(arguments.length, 1, prefix);
    if (this.#status !== "RUNNING") return;
    // Fast path: no transferables
    if (
      transferOrOptions === undefined ||
      transferOrOptions === null ||
      (arguments.length <= 1)
    ) {
      op_host_post_message_raw(
        this.#id,
        serializeMessageData(message, (err) => {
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
    const data = serializeJsMessageData(message, transfer);
    hostPostMessage(this.#id, data);
  }

  terminate() {
    if (this.#status !== "TERMINATED") {
      this.#status = "TERMINATED";
      hostTerminateWorker(this.#id);
    }
  }

  [SymbolFor("Deno.privateCustomInspect")](inspect, inspectOptions) {
    return inspect(
      createFilteredInspectProxy({
        object: this,
        evaluate: ObjectPrototypeIsPrototypeOf(WorkerPrototype, this),
        keys: [
          "onerror",
          "onmessage",
          "onmessageerror",
        ],
      }),
      inspectOptions,
    );
  }
}

// (Ende only.) Its attributes and operations are enumerable, as Web IDL
// specifies.
webidl.configureInterface(Worker);
const WorkerPrototype = Worker.prototype;
ObjectDefineProperty(WorkerPrototype, SymbolToStringTag, {
  __proto__: null,
  value: "Worker",
  writable: false,
  enumerable: false,
  configurable: true,
});

defineEventHandler(Worker.prototype, "error");
defineEventHandler(Worker.prototype, "message");
defineEventHandler(Worker.prototype, "messageerror");

webidl.converters["WorkerType"] = webidl.createEnumConverter("WorkerType", [
  "classic",
  "module",
]);

// Sandboxed extensions (`extension:@scope/name`). The module an app imports
// is a generated proxy that calls `start` once and `call` per export; the
// extension itself runs in its own worker with its own permissions, started
// by Rust from the app's configuration alone (op_create_extension_worker).
// Only values that can be structured-cloned cross, plus `Ende.Root`s, which
// are transferred (see ext/fs/30_fs.js).

/** name -> { worker, ready, pending, nextId, failure } */
const extensionWorkers = new SafeMap();

function startExtension(name) {
  let extension = MapPrototypeGet(extensionWorkers, name);
  if (extension === undefined) {
    const id = op_create_extension_worker(name);
    const worker = new Worker(existingWorkerKey, {
      id,
      name: `extension:${name}`,
      onClose: () => failExtension(current, stoppedError(`extension:${name}`)),
    });
    extension = {
      worker,
      ready: undefined,
      resolveReady: undefined,
      rejectReady: undefined,
      pending: new SafeMap(),
      nextId: 0,
      failure: undefined,
    };
    const current = extension;
    current.ready = new Promise((resolve, reject) => {
      current.resolveReady = resolve;
      current.rejectReady = reject;
    });
    worker.onmessage = (event) => onExtensionMessage(current, event.data);
    worker.onerror = (event) => {
      event.preventDefault();
      failExtension(current, new Error(event.message));
    };
    MapPrototypeSet(extensionWorkers, name, extension);
  }
  return extension.ready;
}

// A worker that closed (`Ende.exit()`, `close()`) fails the calls in flight
// and later ones instead of leaving them pending forever.
function stoppedError(label) {
  return new Error(
    `${label} stopped: its worker exited or failed, so calls into it fail`,
  );
}

function failExtension(extension, error) {
  if (extension.failure !== undefined) return;
  extension.failure = error;
  extension.rejectReady(error);
  const pending = extension.pending;
  extension.pending = new SafeMap();
  MapPrototypeForEach(pending, (call) => call.reject(error));
}

function onExtensionMessage(extension, data) {
  if (data === null || typeof data !== "object") return;
  if (data.ready === true) {
    // An idle extension doesn't keep the process alive; a call in flight
    // does (see callExtension).
    extension.worker[privateWorkerRef](false);
    extension.resolveReady();
    return;
  }
  const call = MapPrototypeGet(extension.pending, data.id);
  if (call === undefined) return;
  MapPrototypeDelete(extension.pending, data.id);
  if (extension.pending.size === 0) {
    extension.worker[privateWorkerRef](false);
  }
  if (data.ok === true) {
    call.resolve(data.value);
  } else if (data.error !== null && typeof data.error === "object") {
    call.reject(reviveOrInvalid("The extension", data.error));
  } else {
    call.reject(data.thrown);
  }
}

function callExtension(name, exportName, args) {
  const extension = MapPrototypeGet(extensionWorkers, name);
  if (extension === undefined) {
    return PromiseReject(
      new Error(`Extension "${name}" hasn't been started`),
    );
  }
  if (extension.failure !== undefined) {
    return PromiseReject(extension.failure);
  }
  const shared = sharedMemoryIn(args, "args");
  if (shared !== undefined) {
    return PromiseReject(sharedMemoryError(shared[0], shared[1]));
  }
  const id = extension.nextId++;
  try {
    extension.worker.postMessage(
      { id, name: exportName, args },
      transferredRoots(args),
    );
  } catch (error) {
    return PromiseReject(error);
  }
  if (extension.pending.size === 0) {
    extension.worker[privateWorkerRef](true);
  }
  return new Promise((resolve, reject) => {
    MapPrototypeSet(extension.pending, id, { resolve, reject });
  });
}

// What shares memory, if `value` is that: a SharedArrayBuffer, or a view of
// one. The worker of a sandbox or an extension refuses to send or receive
// one (`JsRuntime::refuse_shared_memory`); this names it where it is sent.
// (A shared `WebAssembly.Memory` is refused there too.)
function sharedMemory(value) {
  if (core.isSharedArrayBuffer(value)) return "a SharedArrayBuffer";
  if (core.isArrayBufferView(value)) {
    const buffer = core.isDataView(value)
      ? DataViewPrototypeGetBuffer(value)
      : TypedArrayPrototypeGetBuffer(value);
    if (core.isSharedArrayBuffer(buffer)) {
      return "a view of a SharedArrayBuffer";
    }
  }
  return undefined;
}

function sharedMemoryError(path, what) {
  return new TypeError(
    `${path} is ${what}, which would share memory across the sandbox boundary`,
  );
}

// [path, what] of the first value in `value` that shares memory (see
// `sharedMemory`), through arrays, objects' own data, Maps and Sets: what
// structured clone copies. The path is only built for the one found, as
// `trail`, the steps from `value` to it, innermost first (Ende only: it
// was built for every property of a large value).
function sharedMemoryIn(value, path) {
  const trail = [];
  const what = findSharedMemory(value, new SafeSet(), trail);
  if (what === undefined) return undefined;
  for (let i = trail.length - 1; i >= 0; i--) {
    const step = trail[i];
    path = step.index === undefined
      ? (ArrayIsArray(step.parent)
        ? `${path}[${step.key}]`
        : childPath(path, step.key))
      : `${path}${step.index}`;
  }
  return [path, what];
}

function findSharedMemory(value, seen, trail) {
  if (value === null || typeof value !== "object") return undefined;
  const what = sharedMemory(value);
  if (what !== undefined) return what;
  if (SetPrototypeHas(seen, value)) return undefined;
  SetPrototypeAdd(seen, value);
  let found;
  if (core.isMap(value)) {
    let i = 0;
    MapPrototypeForEach(value, (item, key) => {
      const at = `.entries()[${i++}]`;
      if (found === undefined) {
        found = findSharedMemory(key, seen, trail);
        if (found !== undefined) {
          ArrayPrototypePush(trail, { index: `${at}[0]` });
          return;
        }
        found = findSharedMemory(item, seen, trail);
        if (found !== undefined) {
          ArrayPrototypePush(trail, { index: `${at}[1]` });
        }
      }
    });
    return found;
  }
  if (core.isSet(value)) {
    let i = 0;
    SetPrototypeForEach(value, (item) => {
      const at = `.values()[${i++}]`;
      if (found === undefined) {
        found = findSharedMemory(item, seen, trail);
        if (found !== undefined) ArrayPrototypePush(trail, { index: at });
      }
    });
    return found;
  }
  if (isLeaf(value)) return undefined;
  const keys = ObjectKeys(value);
  for (let i = 0; i < keys.length; i++) {
    const descriptor = ObjectGetOwnPropertyDescriptor(value, keys[i]);
    if (descriptor === undefined || !ObjectHasOwn(descriptor, "value")) {
      continue;
    }
    found = findSharedMemory(descriptor.value, seen, trail);
    if (found !== undefined) {
      ArrayPrototypePush(trail, { parent: value, key: keys[i] });
      return found;
    }
  }
  return undefined;
}

/** The `Ende.Root`s inside `value`, which are transferred rather than cloned. */
function transferredRoots(value, roots = [], seen = new SafeSet()) {
  if (value === null || typeof value !== "object") return roots;
  if (SetPrototypeHas(seen, value)) return roots;
  SetPrototypeAdd(seen, value);
  if (value[core.hostObjectBrand] === "EndeRoot") {
    ArrayPrototypePush(roots, value);
    return roots;
  }
  if (ArrayIsArray(value)) {
    for (let i = 0; i < value.length; i++) {
      transferredRoots(value[i], roots, seen);
    }
  } else if (ObjectGetPrototypeOf(value) === ObjectPrototype) {
    const values = ObjectValues(value);
    for (let i = 0; i < values.length; i++) {
      transferredRoots(values[i], roots, seen);
    }
  }
  return roots;
}

// An error thrown in an extension, sent as `{ name, message, stack,
// isDOMException }`: the structured clone of an error keeps only the
// built-in error types, not `Ende.errors.*` or `DOMException`.
const builtinErrors = {
  __proto__: null,
  Error,
  EvalError,
  RangeError,
  ReferenceError,
  SyntaxError,
  TypeError,
  URIError,
};

// `name` and `message` come from the extension, so they're data: only an
// own property of the error tables picks a class (never `constructor` or
// `hasOwnProperty`), and anything that fails to construct becomes a plain
// `Error` carrying the same name and message.
// `described` comes from another thread, so it is data: a name, message or
// stack that isn't a string is replaced, never converted (converting one
// could call code, or throw in the message handler).
function reviveExtensionError(described) {
  const name = typeof described?.name === "string" ? described.name : "Error";
  const message = typeof described?.message === "string"
    ? described.message
    : "";
  const stack = typeof described?.stack === "string"
    ? described.stack
    : `${name}: ${message}`;
  const isDOMException = described?.isDOMException;
  const { errors } = core.loadExtScript("ext:runtime/01_errors.js");
  let error;
  try {
    if (isDOMException === true) {
      error = new DOMException(message, name);
    } else if (
      typeof name === "string" && ObjectHasOwn(errors, name) &&
      typeof errors[name] === "function"
    ) {
      error = new errors[name](message);
    } else if (
      typeof name === "string" && ObjectHasOwn(builtinErrors, name)
    ) {
      error = new builtinErrors[name](message);
    }
  } catch {
    error = undefined;
  }
  if (error === undefined) {
    error = new Error(message);
    ObjectDefineProperty(error, "name", {
      __proto__: null,
      value: name,
      writable: true,
      configurable: true,
    });
  }
  ObjectDefineProperty(error, "stack", {
    __proto__: null,
    value: stack,
    writable: true,
    configurable: true,
  });
  return error;
}

// Revives an error a worker sent, or, if that fails, an error saying the
// worker sent an invalid one: a malformed reply rejects its call, it never
// throws out of the message handler.
function reviveOrInvalid(label, described) {
  try {
    return reviveExtensionError(described);
  } catch {
    return new TypeError(`${label} sent an invalid error`);
  }
}

// Sandboxed packages (`isolate` in ende.json). An import of a sandboxed
// module from outside its sandbox gets a generated proxy that calls `start`
// once; the sandbox itself runs in a worker of its own, started by Rust from
// the app's configuration alone (op_create_sandbox_worker), whose
// permissions are the rule's grant checked together with the app's own. One
// worker serves every entry of a sandbox: its main module (the harness, see
// cli/isolate/sandbox.rs) calls `serve`.
//
// Both sides speak one protocol over the worker's messages, and only
// structured-clone data crosses, so no object, prototype or global is shared
// (S3). Plain data is structured-cloned as it is. A value holding a function,
// or an object with methods, is sent as a tree (see `encode`) in which each
// of those is a handle: an id in the sender's table of exports, with the
// names of its methods. The receiver makes a stand-in for it (see `decode`)
// whose calls are messages back to the sender, which runs them on the
// original, in its own thread, with its own permissions. So a function the
// app passes into a sandbox runs with the app's authority when the sandbox
// calls it: a capability the app hands over. Only the names the sender listed
// can be called, so a handle never leads to `constructor`, a prototype or a
// global of the other side, and `then` is never one of them, so a stand-in
// is never a thenable. A stand-in that is garbage-collected releases its
// handle (FinalizationRegistry), and the sender drops the original once
// every stand-in it sent for it is released.
//
// Into a sandbox (from the app, or from an outer sandbox into one nested in
// it), where a call through a handle would run with more authority than the
// sandbox has, only the sender's own code crosses as a handle (see
// `refusedGoingDown`), and errors keep only their name, message and cause.
// What a sandbox sends up is unchanged.
//
// Calls into the sandbox of a rule with `"sync": true` block the importer's
// thread until they return (see `requestSync`): every call through a handle
// of that connection, so its functions, `new`, statics and the methods of
// what they return. Calls the sandbox makes back stay async.
//
// Extensions keep their own clone-only protocol (`callExtension`).

/** stand-in -> { connection, id, kind }: the handle a stand-in calls. */
const handleOwners = new SafeWeakMap();
/** The methods `adopt` gives stand-ins. */
const standInMethods = new SafeWeakSet();
// Names a handle never has as methods: what `Object.prototype` and
// `Function.prototype` already have (`toString`, `valueOf`,
// `hasOwnProperty`, `constructor`, `__proto__`, `call`, `apply`, `bind`, ...),
// and the hooks the language and JSON call on their own (`then`, `toJSON`).
// A stand-in keeps the receiver's own, so coercion, `JSON.stringify` and
// `await` never call into the other side (where a rejection nobody awaits
// would end the app). Symbol-keyed methods never cross at all.
const NOT_METHODS = new SafeSet(["then", "toJSON"]);
const NOT_METHODS_OF = [ObjectPrototype, FunctionPrototype];
for (let i = 0; i < NOT_METHODS_OF.length; i++) {
  const names = ObjectGetOwnPropertyNames(NOT_METHODS_OF[i]);
  for (let j = 0; j < names.length; j++) {
    SetPrototypeAdd(NOT_METHODS, names[j]);
  }
}
// Where the sender's own code is defined: the modules it loads.
const OWN_CODE_SCHEMES = ["file:", "http:", "https:", "data:", "blob:"];
const CLASS_SOURCE = new SafeRegExp("^class\\b");
const IDENTIFIER = new SafeRegExp("^[A-Za-z_$][\\w$]*$");
const THEN_EXPORT =
  "a then export, which would make the module look like a promise";

// `down`: values this side sends go into a sandbox (see `refusedGoingDown`).
function createConnection(label, post, down = false) {
  const connection = {
    label,
    down,
    /** (message, transfer) => void */
    post,
    failure: undefined,
    nextRequest: 0,
    /** request id -> { resolve, reject } */
    pending: new SafeMap(),
    /** handle id -> { target, kind, name, methods, sent } */
    exports: new SafeMap(),
    /** target -> handle id */
    exportIds: new SafeWeakMap(),
    nextHandle: 0,
    /** handle id -> { ref, counter }: function and class stand-ins */
    imported: new SafeMap(),
    registry: undefined,
    /** Called with true when a request starts and none was pending, with
     * false when the last one ends. */
    busy: undefined,
    /** Calls through this connection's handles block (see `requestSync`). */
    sync: false,
    /** For `sync`: blocks until the next message comes, and returns it
     * (undefined once the other side stopped). */
    waitForMessage: undefined,
    /** For `sync`: handles a message as the message event does. */
    onMessage: undefined,
  };
  connection.registry = new SafeFinalizationRegistry((counter) =>
    releaseImport(connection, counter)
  );
  return connection;
}

// A worker that closed (`Ende.exit()`, `close()`) or failed rejects the
// requests in flight and later ones.
function failConnection(connection, error) {
  if (connection.failure !== undefined) return;
  connection.failure = error;
  connection.rejectReady?.(error);
  const pending = connection.pending;
  connection.pending = new SafeMap();
  MapPrototypeForEach(pending, (call) => call.reject(error));
}

function own(data, key) {
  return ObjectHasOwn(data, key) ? data[key] : undefined;
}

function invalidMessage(connection) {
  return new TypeError(`${connection.label} sent an invalid message`);
}

function isClass(value) {
  try {
    return RegExpPrototypeTest(CLASS_SOURCE, FunctionPrototypeToString(value));
  } catch {
    return false;
  }
}

// Values that are structured-cloned (or, for `Ende.Root`s, transferred) as
// they are, even inside a tree: built-in data, errors, host objects, and
// what can't be cloned at all (posting it fails, as before).
function isLeaf(value) {
  return value[core.hostObjectBrand] !== undefined || core.isDate(value) ||
    core.isRegExp(value) || core.isMap(value) || core.isSet(value) ||
    core.isAnyArrayBuffer(value) || core.isArrayBufferView(value) ||
    core.isNativeError(value) ||
    ObjectPrototypeIsPrototypeOf(ErrorPrototype, value) ||
    core.isBoxedPrimitive(value) || core.isPromise(value) ||
    core.isWeakMap(value) || core.isWeakSet(value);
}

// The methods of `target`: its own function-valued data properties and
// those of its prototypes, up to `stop` (Object.prototype for objects,
// Function.prototype for functions and classes, whose methods are their
// statics). The nearest property of a name wins, so a method shadowed by
// data or an accessor isn't one. Getters and setters are left out, and so
// are the `NOT_METHODS`.
function methodsOf(target, stop) {
  const methods = new SafeMap();
  // The common case, a plain or null-prototype object: its own properties are all
  // there is, so nothing can shadow anything (Ende only: it saves a Set and
  // a lookup per property on large values).
  const prototype = ObjectGetPrototypeOf(target);
  if (target !== stop && (prototype === stop || prototype === null)) {
    const names = ObjectGetOwnPropertyNames(target);
    for (let i = 0; i < names.length; i++) {
      const name = names[i];
      if (SetPrototypeHas(NOT_METHODS, name)) continue;
      const descriptor = ObjectGetOwnPropertyDescriptor(target, name);
      if (
        descriptor !== undefined && ObjectHasOwn(descriptor, "value") &&
        typeof descriptor.value === "function"
      ) {
        MapPrototypeSet(methods, name, descriptor.value);
      }
    }
    return methods;
  }
  const seen = new SafeSet();
  for (
    let object = target;
    object !== null && object !== stop;
    object = ObjectGetPrototypeOf(object)
  ) {
    const names = ObjectGetOwnPropertyNames(object);
    for (let i = 0; i < names.length; i++) {
      const name = names[i];
      if (SetPrototypeHas(seen, name)) continue;
      SetPrototypeAdd(seen, name);
      if (SetPrototypeHas(NOT_METHODS, name)) continue;
      const descriptor = ObjectGetOwnPropertyDescriptor(object, name);
      if (
        descriptor !== undefined && ObjectHasOwn(descriptor, "value") &&
        typeof descriptor.value === "function"
      ) {
        MapPrototypeSet(methods, name, descriptor.value);
      }
    }
  }
  return methods;
}

// Whether `value` holds a function or an object with methods, through
// arrays and the own data properties of objects (what `encode` copies). If
// not, a value going up is structured-cloned as before; going down, every
// value is sent as a tree (see `sendValue`).
function needsHandles(value, seen = new SafeSet()) {
  if (typeof value === "function") return true;
  if (
    value === null || typeof value !== "object" ||
    SetPrototypeHas(seen, value) || isLeaf(value)
  ) {
    return false;
  }
  SetPrototypeAdd(seen, value);
  if (ArrayIsArray(value)) {
    for (let i = 0; i < value.length; i++) {
      if (needsHandles(value[i], seen)) return true;
    }
    return false;
  }
  if (methodsOf(value, ObjectPrototype).size > 0) return true;
  const keys = ObjectKeys(value);
  for (let i = 0; i < keys.length; i++) {
    const descriptor = ObjectGetOwnPropertyDescriptor(value, keys[i]);
    if (
      descriptor !== undefined && ObjectHasOwn(descriptor, "value") &&
      needsHandles(descriptor.value, seen)
    ) {
      return true;
    }
  }
  return false;
}

function isError(value) {
  return core.isNativeError(value) ||
    ObjectPrototypeIsPrototypeOf(ErrorPrototype, value);
}

// Whether `fn` is code the sender wrote: defined in a module its loader
// loaded (op_sandbox_function_origin looks the function's script up in the
// module map, so `eval`, `new Function` and their `sourceURL` don't count).
// Native and bound functions have no module, and Ende's own code is `ext:`,
// so neither is (fail closed). A stand-in, and its methods, count as the
// sender's: they only call into the side that sent them, with that side's
// authority, which the sender holds anyway.
function isOwnCode(fn) {
  if (handleOwners.has(fn) || standInMethods.has(fn)) return true;
  const origin = op_sandbox_function_origin(fn);
  if (typeof origin !== "string") return false;
  for (let i = 0; i < OWN_CODE_SCHEMES.length; i++) {
    if (StringPrototypeStartsWith(origin, OWN_CODE_SCHEMES[i])) return true;
  }
  return false;
}

function nameOf(prototype) {
  const constructor = ObjectGetOwnPropertyDescriptor(prototype, "constructor")
    ?.value;
  const name = typeof constructor === "function"
    ? ObjectGetOwnPropertyDescriptor(constructor, "name")?.value
    : undefined;
  return typeof name === "string" && name !== "" ? name : "object";
}

function instanceOf(name) {
  return `an instance of ${name}`;
}

// Why `methods` (of an object or a function sent down) aren't all the
// sender's own code: [name, what] of the first that isn't.
function foreignMethod(methods) {
  let found;
  MapPrototypeForEach(methods, (method, name) => {
    if (found !== undefined || isOwnCode(method)) return;
    const origin = op_sandbox_function_origin(method);
    found = [
      name,
      typeof origin === "string"
        ? "a method of Ende's own code"
        : "a method defined in no module (native, bound, or made by eval or new Function)",
    ];
  });
  return found;
}

// Why built-in data (a leaf) sent down can't cross, if it can't: it has
// methods of its own, or is an instance of a class of the sender's that
// extends a built-in one (structured clone would drop that code).
function ownCodeOfData(value) {
  if (value[core.hostObjectBrand] !== undefined || isError(value)) {
    return undefined;
  }
  // Without indices: a large typed array's are many, and never methods.
  const names = op_sandbox_own_names(value);
  if (!ArrayIsArray(names)) return "built-in data that can't be inspected";
  for (let i = 0; i < names.length; i++) {
    const descriptor = ObjectGetOwnPropertyDescriptor(value, names[i]);
    if (
      descriptor !== undefined && ObjectHasOwn(descriptor, "value") &&
      typeof descriptor.value === "function"
    ) {
      return `${
        instanceOf(nameOf(ObjectGetPrototypeOf(value)))
      } with methods of its own`;
    }
  }
  for (
    let prototype = ObjectGetPrototypeOf(value);
    prototype !== null;
    prototype = ObjectGetPrototypeOf(prototype)
  ) {
    const constructor = ObjectGetOwnPropertyDescriptor(prototype, "constructor")
      ?.value;
    if (typeof constructor === "function" && isOwnCode(constructor)) {
      const builtin = ObjectGetPrototypeOf(prototype);
      return `${instanceOf(nameOf(prototype))}, which extends ${
        builtin === null ? "a built-in type" : nameOf(builtin)
      }`;
    }
  }
  return undefined;
}

// Why `value`, an object with `methods` sent down into a sandbox, can't
// cross as a handle, if it can't: as [path suffix, what]. Only the sender's
// own code may: a plain object (prototype `Object.prototype` or `null`), or
// an instance whose every prototype up to `Object.prototype` is a class of
// the sender's (its own `constructor` is the sender's code, and that
// constructor's `prototype` is it), and every method the sender's code.
// Anything else (`Ende`, `globalThis`, an `FsFile`, a `Request`, a class
// extending `EventTarget`) would hand the sandbox methods that run with the
// sender's authority but that it didn't write.
function refusedGoingDown(value, methods) {
  const first = ObjectGetPrototypeOf(value);
  for (
    let prototype = first;
    prototype !== ObjectPrototype && prototype !== null;
    prototype = ObjectGetPrototypeOf(prototype)
  ) {
    const constructor = ObjectGetOwnPropertyDescriptor(prototype, "constructor")
      ?.value;
    if (
      typeof constructor !== "function" || !isOwnCode(constructor) ||
      ObjectGetOwnPropertyDescriptor(constructor, "prototype")?.value !==
        prototype
    ) {
      return [
        "",
        prototype === first
          ? instanceOf(nameOf(prototype))
          : `${instanceOf(nameOf(first))}, which extends ${nameOf(prototype)}`,
      ];
    }
  }
  const method = foreignMethod(methods);
  return method === undefined
    ? undefined
    : [childPath("", method[0]), method[1]];
}

function childPath(path, key) {
  if (typeof key === "number") return `${path}[${key}]`;
  return RegExpPrototypeTest(IDENTIFIER, key)
    ? `${path}.${key}`
    : `${path}[${JSONStringify(key)}]`;
}

function refusal(path, what) {
  const sender = serving === undefined
    ? "the app's"
    : `isolate["${serving}"]'s`;
  return new TypeError(
    `${path} is ${what}, which isn't ${sender} own code; pass a function that does what the sandbox needs instead`,
  );
}

// The tree `value` is sent as:
// - a primitive: as it is (a leaner form of ["v", primitive], which
//   `decode` still takes);
// - ["v", leaf]: structured-cloned (`isLeaf` values);
// - ["a", items]: an array, item by item (holes and other properties are
//   left out);
// - ["p", props, handle?]: an object's own enumerable data, as a flat list
//   [key, tree, key, tree, ...] (a getter is read, as structured clone reads
//   it), and, if it has methods, the handle they are called through. (The
//   same with [key, tree] pairs is ["o", props, handle?], which `decode`
//   still takes: one array per property, and one per primitive, made a
//   large value several times its size to serialize. Ende only.)
// - ["h", handle]: a function or a class;
// - ["e", { name, message, isDOMException }, cause?]: an error sent down
//   (see `describeGoingDown`);
// - ["m", [[key, value], ...]] and ["s", items]: a Map or Set sent down,
//   entry by entry (going up they are leaves);
// - ["r", index]: the index-th array, object, error, Map or Set already in
//   the tree.
// Every handle sent is pushed to `exported`, and every root to `transfer`.
// `path` names `value` in what is sent, for a refusal going down.
function encode(connection, value, refs, transfer, exported, path) {
  if (typeof value === "function") {
    return ["h", exportHandle(connection, value, exported, undefined, path)];
  }
  if (value === null || typeof value !== "object") return value;
  const index = MapPrototypeGet(refs, value);
  if (index !== undefined) return ["r", index];
  if (isLeaf(value)) {
    const shared = sharedMemory(value);
    if (shared !== undefined) throw sharedMemoryError(path, shared);
    if (connection.down && isError(value)) {
      MapPrototypeSet(refs, value, refs.size);
      const node = ["e", describeGoingDown(value)];
      const cause = ObjectGetOwnPropertyDescriptor(value, "cause");
      if (cause !== undefined && ObjectHasOwn(cause, "value")) {
        node[2] = encode(
          connection,
          cause.value,
          refs,
          transfer,
          exported,
          `${path}.cause`,
        );
      }
      return node;
    }
    if (connection.down) {
      const what = ownCodeOfData(value);
      if (what !== undefined) throw refusal(path, what);
      if (core.isMap(value)) {
        MapPrototypeSet(refs, value, refs.size);
        const entries = [];
        MapPrototypeForEach(value, (item, key) => {
          const at = `${path}.entries()[${entries.length}]`;
          ArrayPrototypePush(entries, [
            encode(connection, key, refs, transfer, exported, `${at}[0]`),
            encode(connection, item, refs, transfer, exported, `${at}[1]`),
          ]);
        });
        return ["m", entries];
      }
      if (core.isSet(value)) {
        MapPrototypeSet(refs, value, refs.size);
        const items = [];
        SetPrototypeForEach(value, (item) => {
          const at = `${path}.values()[${items.length}]`;
          ArrayPrototypePush(
            items,
            encode(connection, item, refs, transfer, exported, at),
          );
        });
        return ["s", items];
      }
    }
    if (
      value[core.hostObjectBrand] === "EndeRoot" &&
      !ArrayPrototypeIncludes(transfer, value)
    ) {
      ArrayPrototypePush(transfer, value);
    }
    return ["v", value];
  }
  MapPrototypeSet(refs, value, refs.size);
  if (ArrayIsArray(value)) {
    const items = [];
    for (let i = 0; i < value.length; i++) {
      items[i] = encode(
        connection,
        value[i],
        refs,
        transfer,
        exported,
        childPath(path, i),
      );
    }
    return ["a", items];
  }
  const methods = methodsOf(value, ObjectPrototype);
  if (connection.down && methods.size > 0) {
    const refused = refusedGoingDown(value, methods);
    if (refused !== undefined) {
      throw refusal(`${path}${refused[0]}`, refused[1]);
    }
  }
  const props = [];
  const keys = ObjectKeys(value);
  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    const descriptor = ObjectGetOwnPropertyDescriptor(value, key);
    if (descriptor === undefined) continue;
    const isData = ObjectHasOwn(descriptor, "value");
    // A method: called through the handle, not copied.
    if (isData && typeof descriptor.value === "function") continue;
    const item = isData ? descriptor.value : value[key];
    if (SetPrototypeHas(NOT_METHODS, key) && typeof item === "function") {
      continue;
    }
    ArrayPrototypePush(
      props,
      key,
      encode(connection, item, refs, transfer, exported, childPath(path, key)),
    );
  }
  if (methods.size === 0) return ["p", props];
  return ["p", props, exportHandle(connection, value, exported, methods)];
}

// Adds `target` to the exports (once: the same target keeps its id while
// any stand-in for it lives) and returns its handle.
function exportHandle(connection, target, exported, methods, path) {
  let kind = "object";
  let name = "";
  if (typeof target === "function") {
    // A class's stand-in, passed on (a nested sandbox's class), is one too.
    kind = handleOwners.get(target)?.kind === "class" || isClass(target)
      ? "class"
      : "function";
    methods = methodsOf(target, FunctionPrototype);
    // Going down, any function crosses (a capability passed on purpose),
    // but only the sender's own functions bring their statics, which must
    // be its own code too.
    if (connection.down) {
      if (!isOwnCode(target)) {
        methods = new SafeMap();
      } else {
        const method = foreignMethod(methods);
        if (method !== undefined) {
          throw refusal(childPath(path, method[0]), method[1]);
        }
      }
    }
    const descriptor = ObjectGetOwnPropertyDescriptor(target, "name");
    if (typeof descriptor?.value === "string") name = descriptor.value;
  }
  let id = connection.exportIds.get(target);
  let record = id === undefined
    ? undefined
    : MapPrototypeGet(connection.exports, id);
  if (record === undefined) {
    id = connection.nextHandle++;
    record = { target, kind, name, methods, sent: 0 };
    connection.exportIds.set(target, id);
    MapPrototypeSet(connection.exports, id, record);
  } else {
    record.methods = methods;
  }
  // One per stand-in the receiver makes or reuses for it; each release
  // gives back what it was sent (see `releaseImport`).
  record.sent++;
  ArrayPrototypePush(exported, id);
  const names = [];
  MapPrototypeForEach(methods, (_, key) => ArrayPrototypePush(names, key));
  return { id, kind, name, methods: names };
}

// The receiver released `count` stand-ins of handle `id`. A count from the
// other side is only ever its own loss: a wrong one drops the original
// early, and its own calls through the handle fail.
function releaseExport(connection, id, count) {
  const record = MapPrototypeGet(connection.exports, id);
  if (record === undefined) return;
  record.sent -= typeof count === "number" && count >= 1 ? count : 1;
  if (record.sent > 0) return;
  MapPrototypeDelete(connection.exports, id);
  if (connection.exportIds.get(record.target) === id) {
    connection.exportIds.delete(record.target);
  }
}

function decodeValue(connection, data) {
  return ObjectHasOwn(data, "node")
    ? decode(connection, data.node, [])
    : own(data, "value");
}

// An own data property of `object`, a fresh plain object: defined, so
// `__proto__` is an own property, never a prototype. A key nothing in its
// prototype chain has is created by plain assignment, which gives the same
// property without going through the slow define path (Ende only); any
// other key (an inherited setter, `__proto__`) is defined.
function defineData(object, key, value) {
  if (ReflectHas(object, key)) {
    ObjectDefineProperty(object, key, {
      __proto__: null,
      value,
      writable: true,
      enumerable: true,
      configurable: true,
    });
  } else {
    object[key] = value;
  }
}

// Builds what a tree from `encode` stands for, in this realm: data is
// copied into fresh objects (keys are defined, so `__proto__` is an own
// property, never a prototype), and every handle becomes a stand-in.
function decode(connection, node, refs) {
  if (!ArrayIsArray(node)) {
    // A primitive stands for itself; anything else isn't a node.
    if (
      node !== null && (typeof node === "object" || typeof node === "function")
    ) {
      throw invalidMessage(connection);
    }
    return node;
  }
  switch (node[0]) {
    case "v":
      return node[1];
    case "r": {
      const index = node[1];
      if (typeof index !== "number" || !(index >= 0 && index < refs.length)) {
        throw invalidMessage(connection);
      }
      return refs[index];
    }
    case "a": {
      const items = node[1];
      if (!ArrayIsArray(items)) throw invalidMessage(connection);
      const array = [];
      ArrayPrototypePush(refs, array);
      for (let i = 0; i < items.length; i++) {
        array[i] = decode(connection, items[i], refs);
      }
      return array;
    }
    case "o":
    case "p": {
      const props = node[1];
      if (!ArrayIsArray(props)) throw invalidMessage(connection);
      const pairs = node[0] === "o";
      if (!pairs && props.length % 2 !== 0) throw invalidMessage(connection);
      const object = {};
      ArrayPrototypePush(refs, object);
      for (let i = 0; i < props.length; i += pairs ? 1 : 2) {
        let key;
        let item;
        if (pairs) {
          const prop = props[i];
          if (!ArrayIsArray(prop)) throw invalidMessage(connection);
          key = prop[0];
          item = prop[1];
        } else {
          key = props[i];
          item = props[i + 1];
        }
        if (typeof key !== "string") throw invalidMessage(connection);
        const value = decode(connection, item, refs);
        if (SetPrototypeHas(NOT_METHODS, key) && typeof value === "function") {
          continue;
        }
        defineData(object, key, value);
      }
      if (node.length > 2) {
        const handle = handleOf(connection, node[2]);
        if (handle.kind !== "object") throw invalidMessage(connection);
        adopt(connection, object, handle);
      }
      return object;
    }
    case "h":
      return importFunction(connection, handleOf(connection, node[1]));
    case "m": {
      const entries = node[1];
      if (!ArrayIsArray(entries)) throw invalidMessage(connection);
      // A plain Map, as structured clone would give, not a SafeMap.
      // deno-lint-ignore ende-internal/prefer-primordials
      const map = new Map();
      ArrayPrototypePush(refs, map);
      for (let i = 0; i < entries.length; i++) {
        const entry = entries[i];
        if (!ArrayIsArray(entry)) throw invalidMessage(connection);
        MapPrototypeSet(
          map,
          decode(connection, entry[0], refs),
          decode(connection, entry[1], refs),
        );
      }
      return map;
    }
    case "s": {
      const items = node[1];
      if (!ArrayIsArray(items)) throw invalidMessage(connection);
      // A plain Set, as structured clone would give, not a SafeSet.
      // deno-lint-ignore ende-internal/prefer-primordials
      const set = new Set();
      ArrayPrototypePush(refs, set);
      for (let i = 0; i < items.length; i++) {
        SetPrototypeAdd(set, decode(connection, items[i], refs));
      }
      return set;
    }
    case "e": {
      const described = node[1];
      if (described === null || typeof described !== "object") {
        throw invalidMessage(connection);
      }
      const name = typeof own(described, "name") === "string"
        ? described.name
        : "Error";
      const message = typeof own(described, "message") === "string"
        ? described.message
        : "";
      const error = reviveExtensionError({
        name,
        message,
        stack: `${name}: ${message}`,
        isDOMException: own(described, "isDOMException") === true,
      });
      ArrayPrototypePush(refs, error);
      if (node.length > 2) {
        ObjectDefineProperty(error, "cause", {
          __proto__: null,
          value: decode(connection, node[2], refs),
          writable: true,
          enumerable: false,
          configurable: true,
        });
      }
      return error;
    }
  }
  throw invalidMessage(connection);
}

function handleOf(connection, handle) {
  if (
    handle === null || typeof handle !== "object" ||
    typeof own(handle, "id") !== "number"
  ) {
    throw invalidMessage(connection);
  }
  const name = own(handle, "name");
  const methods = own(handle, "methods");
  return {
    id: handle.id,
    kind: own(handle, "kind"),
    name: typeof name === "string" ? name : "",
    methods: ArrayIsArray(methods) ? methods : [],
  };
}

// Makes `standIn` the stand-in of `handle`: gives it the handle's methods
// and releases the handle once it is collected. The methods hold the
// stand-in, so a method kept on its own keeps the handle too.
function adopt(connection, standIn, handle) {
  handleOwners.set(standIn, {
    connection,
    id: handle.id,
    kind: handle.kind,
  });
  const methods = handle.methods;
  for (let i = 0; i < methods.length; i++) {
    const name = methods[i];
    if (
      typeof name !== "string" || SetPrototypeHas(NOT_METHODS, name) ||
      ObjectHasOwn(standIn, name)
    ) {
      continue;
    }
    const method = (...args) => callHandle(standIn, { method: name }, args);
    standInMethods.add(method);
    ObjectDefineProperty(method, "name", {
      __proto__: null,
      value: name,
      configurable: true,
    });
    ObjectDefineProperty(standIn, name, {
      __proto__: null,
      value: method,
      writable: true,
      enumerable: false,
      configurable: true,
    });
  }
  const counter = { id: handle.id, count: 1 };
  connection.registry.register(standIn, counter);
  return counter;
}

// The stand-in of a function or class handle. While one lives, receiving
// the handle again returns it, so a function passed twice is the same
// function on this side.
function importFunction(connection, handle) {
  if (handle.kind !== "function" && handle.kind !== "class") {
    throw invalidMessage(connection);
  }
  const known = MapPrototypeGet(connection.imported, handle.id);
  const existing = known?.ref.deref();
  if (existing !== undefined) {
    known.counter.count++;
    return existing;
  }
  const name = handle.name;
  let standIn;
  if (handle.kind === "class") {
    // `new` resolves to the instance's stand-in: `await new Widget()` (or
    // is it, for a sync rule: `new Widget()`).
    standIn = function (...args) {
      if (new.target === undefined) {
        throw new TypeError(
          `Class constructor ${name} cannot be invoked without 'new'`,
        );
      }
      return callHandle(standIn, { construct: true }, args);
    };
  } else {
    standIn = (...args) => callHandle(standIn, {}, args);
  }
  ObjectDefineProperty(standIn, "name", {
    __proto__: null,
    value: name,
    configurable: true,
  });
  const counter = adopt(connection, standIn, handle);
  MapPrototypeSet(connection.imported, handle.id, {
    ref: new SafeWeakRef(standIn),
    counter,
  });
  return standIn;
}

function releaseImport(connection, counter) {
  const known = MapPrototypeGet(connection.imported, counter.id);
  if (known?.counter === counter) {
    MapPrototypeDelete(connection.imported, counter.id);
  }
  if (connection.failure !== undefined) return;
  connection.post({ release: counter.id, count: counter.count }, []);
}

function callHandle(standIn, message, args) {
  const { connection, id } = handleOwners.get(standIn);
  message.call = id;
  if (message.construct === true) {
    if (connection.sync) {
      return constructed(connection, requestSync(connection, message, args));
    }
    return PromisePrototypeThen(
      request(connection, message, args),
      (value) => constructed(connection, value),
    );
  }
  return connection.sync
    ? requestSync(connection, message, args)
    : request(connection, message, args);
}

// What `new` of a class handle gives: an object (an instance's stand-in, or
// its data), never anything else, which only a forged reply could be (and
// which, from a constructor, would leave `new` its own empty `this`).
function constructed(connection, value) {
  if (
    value === null ||
    (typeof value !== "object" && typeof value !== "function")
  ) {
    throw invalidMessage(connection);
  }
  return value;
}

// Posts `message` carrying `value`, as it is when it needs no handles.
// `path` names it for a refusal going down ("args", "result").
function sendValue(connection, message, value, path) {
  const exported = [];
  let transfer;
  // Going down, always as a tree, so that every error in it, wherever it
  // is (in a Map or Set, behind a getter, a cause), is reduced, and every
  // object is checked; structured clone would keep an error's stack.
  if (connection.down || needsHandles(value)) {
    transfer = [];
    try {
      message.node = encode(
        connection,
        value,
        new SafeMap(),
        transfer,
        exported,
        path,
      );
    } catch (error) {
      for (let i = 0; i < exported.length; i++) {
        releaseExport(connection, exported[i], 1);
      }
      throw error;
    }
  } else {
    const shared = sharedMemoryIn(value, path);
    if (shared !== undefined) throw sharedMemoryError(shared[0], shared[1]);
    message.value = value;
    transfer = transferredRoots(value);
  }
  try {
    connection.post(message, transfer);
  } catch (error) {
    // Nothing was sent, so the receiver never makes these stand-ins.
    for (let i = 0; i < exported.length; i++) {
      releaseExport(connection, exported[i], 1);
    }
    throw error;
  }
}

function request(connection, message, value) {
  if (connection.failure !== undefined) {
    return PromiseReject(connection.failure);
  }
  const id = connection.nextRequest++;
  message.id = id;
  try {
    sendValue(connection, message, value, "args");
  } catch (error) {
    return PromiseReject(error);
  }
  if (connection.pending.size === 0) connection.busy?.(true);
  return new Promise((resolve, reject) => {
    MapPrototypeSet(connection.pending, id, { resolve, reject });
  });
}

// A call into the sandbox of a rule with `"sync": true`: posted as
// `request` posts it, then this thread blocks until its reply comes
// (op_host_recv_message_blocking), so it returns what the call returns or
// throws what it throws. The arguments and the reply go through the
// worker's own messages, as for an async call: nothing is shared between
// the threads, there is no size limit, and roots in the arguments still
// pass `op_host_post_message`'s check (rule B). The messages the sandbox
// sends meanwhile are handled as they come: replies to other requests and
// releases as usual, while a call into this side, which can't run while
// this thread waits, is refused, so the sandbox gets an error instead of a
// deadlock. A worker that stops wakes this thread, and the call fails.
// (Ende only.)
function requestSync(connection, message, value) {
  if (connection.failure !== undefined) throw connection.failure;
  const id = connection.nextRequest++;
  message.id = id;
  sendValue(connection, message, value, "args");
  let settled = false;
  let failed = false;
  let result;
  const call = {
    resolve: (value) => {
      settled = true;
      result = value;
    },
    reject: (error) => {
      settled = true;
      failed = true;
      result = error;
    },
  };
  while (!settled) {
    const data = connection.waitForMessage();
    if (connection.failure !== undefined) throw connection.failure;
    if (data === null || typeof data !== "object") continue;
    if (own(data, "reply") === id) {
      settleReply(connection, call, data);
    } else {
      handleWhileWaiting(connection, data);
    }
  }
  if (failed) throw result;
  return result;
}

// A message that comes while this thread waits for something else: a call
// into this side is refused, if it can be answered at all (see `receive`);
// anything else is handled as the message event handles it, and an error in
// that isn't the wait's.
function handleWhileWaiting(connection, data) {
  if (ObjectHasOwn(data, "call")) {
    if (NumberIsSafeInteger(own(data, "id"))) {
      replyError(connection, data.id, reentrantCall(connection));
    }
  } else {
    try {
      connection.onMessage(data);
    } catch {
      // Ignored, as the message event would drop it.
    }
  }
}

// What a call into this side gets while this thread waits for a sync call
// into the sandbox it comes from.
function reentrantCall(connection) {
  const waiting = serving === undefined ? "the app" : `isolate["${serving}"]`;
  return new TypeError(
    `${connection.label} called back into ${waiting} during a sync call into it, which ${waiting} waits for; call it after the call returns, or drop "sync" from the rule`,
  );
}

// Handles a message from the other side: a reply to one of this side's
// requests, a release, or a call into one of this side's exports (and, in
// a sandbox, `load` of an entry).
function receive(connection, data, load) {
  if (data === null || typeof data !== "object") return;
  if (ObjectHasOwn(data, "reply")) {
    const id = data.reply;
    const call = MapPrototypeGet(connection.pending, id);
    if (call === undefined) return;
    MapPrototypeDelete(connection.pending, id);
    if (connection.pending.size === 0) connection.busy?.(false);
    settleReply(connection, call, data);
  } else if (ObjectHasOwn(data, "release")) {
    releaseExport(connection, data.release, own(data, "count"));
  } else if (
    ObjectHasOwn(data, "call") ||
    (load !== undefined && ObjectHasOwn(data, "load"))
  ) {
    // Only a call that can be answered: its reply echoes the id, and one
    // that isn't a number (a transferred port, say) couldn't even be sent.
    if (!NumberIsSafeInteger(own(data, "id"))) return;
    serveRequest(connection, data, load);
  }
}

// Settles `call` with the reply `data`.
function settleReply(connection, call, data) {
  const error = own(data, "error");
  if (own(data, "ok") === true) {
    let value;
    try {
      value = decodeValue(connection, data);
    } catch (error) {
      call.reject(error);
      return;
    }
    call.resolve(value);
  } else if (error !== null && typeof error === "object") {
    call.reject(reviveOrInvalid(connection.label, error));
  } else if (ObjectHasOwn(data, "node") || ObjectHasOwn(data, "value")) {
    // What was thrown on the way down (see `replyError`).
    let thrown;
    try {
      thrown = decodeValue(connection, data);
    } catch (error) {
      thrown = error;
    }
    call.reject(thrown);
  } else {
    call.reject(own(data, "thrown"));
  }
}

async function serveRequest(connection, data, load) {
  const id = own(data, "id");
  let value;
  try {
    if (!ObjectHasOwn(data, "call")) {
      value = await loadExports(load, data.load);
    } else if (own(data, "construct") === true) {
      // `new` gives the instance, never what a `then` of it resolves to:
      // the other side gets an object, sync or async (see `constructed`).
      // Only `new` of a stand-in (a nested sandbox's class passed on) gives
      // a promise of its instance, which is awaited.
      value = callExport(connection, data);
      if (core.isPromise(value) && isStandInClass(connection, data)) {
        value = await value;
      }
    } else {
      value = await callExport(connection, data);
    }
  } catch (thrown) {
    replyError(connection, id, thrown);
    return;
  }
  try {
    sendValue(connection, { reply: id, ok: true }, value, "result");
  } catch (error) {
    replyError(connection, id, error);
  }
}

// Whether the class `data` constructs is a stand-in (see `serveRequest`).
function isStandInClass(connection, data) {
  const record = MapPrototypeGet(connection.exports, own(data, "call"));
  return record !== undefined && handleOwners.has(record.target);
}

// Runs a call the other side makes through one of this side's handles.
// Only what the handle lists can run: the function itself, `new` of a
// class, or one of its methods, never any other property of the target.
function callExport(connection, data) {
  const record = MapPrototypeGet(connection.exports, own(data, "call"));
  if (record === undefined) {
    throw new TypeError(
      `${connection.label}: the function or object this call is for was released`,
    );
  }
  const args = decodeValue(connection, data);
  if (!ArrayIsArray(args)) throw invalidMessage(connection);
  if (own(data, "construct") === true) {
    if (record.kind !== "class") {
      throw new TypeError(`${record.name || "This"} is not a constructor`);
    }
    return ReflectConstruct(record.target, args);
  }
  const name = own(data, "method");
  if (name === undefined) {
    if (record.kind === "function") {
      return ReflectApply(record.target, undefined, args);
    }
    throw new TypeError(
      record.kind === "class"
        ? `Class constructor ${record.name} cannot be invoked without 'new'`
        : "This object is not a function",
    );
  }
  const method = MapPrototypeGet(record.methods, name);
  if (method === undefined) {
    throw new TypeError(
      `"${typeof name === "string" ? name : "?"}" is not a method of this ${
        record.kind === "object" ? "object" : record.kind
      }`,
    );
  }
  return ReflectApply(method, record.target, args);
}

// Going down, what was thrown is sent as a value (so an error in it keeps
// only its name, message and cause); going up, an error as
// `{ name, message, stack, isDOMException }`, anything else cloned.
function replyError(connection, id, thrown) {
  try {
    if (connection.down) {
      sendValue(connection, { reply: id, ok: false }, thrown, "the error");
      return;
    }
    const error = describeError(thrown);
    connection.post(
      error === undefined
        ? { reply: id, ok: false, thrown }
        : { reply: id, ok: false, error },
      [],
    );
  } catch (failure) {
    try {
      connection.post({
        reply: id,
        ok: false,
        error: connection.down
          ? describeGoingDown(failure)
          : describeError(failure),
      }, []);
    } catch {
      // Not even that could be sent (an error whose fields can't be
      // cloned): a reply that can always be, so the call still settles.
      try {
        connection.post({
          reply: id,
          ok: false,
          error: {
            name: "Error",
            message: "The error couldn't be sent",
            stack: "Error: The error couldn't be sent",
          },
        }, []);
      } catch {
        // The other side is gone: nothing awaits this reply. A handler of
        // its messages never throws.
      }
    }
  }
}

// An error going up crosses as `{ name, message, stack, isDOMException }`
// and is revived on the other side (see `reviveExtensionError`).
function describeError(error) {
  if (ObjectPrototypeIsPrototypeOf(DOMException.prototype, error)) {
    return {
      name: error.name,
      message: error.message,
      stack: error.stack,
      isDOMException: true,
    };
  }
  if (isError(error)) {
    return { name: error.name, message: error.message, stack: error.stack };
  }
  return undefined;
}

// `value` if it is a string, else `fallback`: never converted, which could
// run code or throw.
function stringOr(value, fallback) {
  return typeof value === "string" ? value : fallback;
}

// An error going down keeps its name and message only, as strings (its
// cause goes with it, the same way: see `encode`); the receiver gives it a
// stack of just `name: message`.
function describeGoingDown(error) {
  let name;
  let message;
  try {
    name = stringOr(error.name, "Error");
    message = stringOr(error.message, "");
  } catch {
    name = "Error";
    message = "";
  }
  return {
    name,
    message,
    stack: `${name}: ${message}`,
    isDOMException: ObjectPrototypeIsPrototypeOf(
      DOMException.prototype,
      error,
    ),
  };
}

// --- The app's side (and an outer sandbox's, for a nested one) ---

/** rule -> connection, with { worker, ready, entries } */
const sandboxWorkers = new SafeMap();

// `sync`: the rule's `"sync"` (see `requestSync`).
function sandboxWorker(rule, sync) {
  let sandbox = MapPrototypeGet(sandboxWorkers, rule);
  if (sandbox === undefined) {
    const label = `isolate["${rule}"]`;
    const id = op_create_sandbox_worker(rule);
    const worker = new Worker(existingWorkerKey, {
      id,
      name: label,
      onClose: () => failConnection(current, stoppedError(label)),
    });
    sandbox = createConnection(
      label,
      (message, transfer) => worker.postMessage(message, transfer),
      true,
    );
    const current = sandbox;
    current.worker = worker;
    /** entry -> Promise<SafeMap<name, { kind, value, what }>> */
    current.entries = new SafeMap();
    // An idle sandbox doesn't keep the process alive; a call in flight
    // does.
    current.busy = (busy) => worker[privateWorkerRef](busy);
    current.ready = new Promise((resolve, reject) => {
      current.resolveReady = resolve;
      current.rejectReady = reject;
    });
    current.onMessage = (data) => {
      if (
        data !== null && typeof data === "object" &&
        own(data, "ready") === true
      ) {
        // Only the first one counts (see `busy`).
        if (!current.started) {
          current.started = true;
          worker[privateWorkerRef](false);
          current.resolveReady();
        }
        return;
      }
      receive(current, data, undefined);
    };
    worker.onmessage = (event) => current.onMessage(event.data);
    current.sync = sync === true;
    current.waitForMessage = () => {
      const data = op_host_recv_message_blocking(id);
      if (data === null) {
        failConnection(current, stoppedError(label));
        return undefined;
      }
      try {
        return deserializeJsMessageData(data)[0];
      } catch {
        // It could have been the reply: the call fails, it doesn't wait on.
        throw invalidMessage(current);
      }
    };
    worker.onerror = (event) => {
      event.preventDefault();
      failConnection(
        current,
        new Error(`${stoppedError(label).message}: ${event.message}`),
      );
    };
    MapPrototypeSet(sandboxWorkers, rule, sandbox);
  }
  return sandbox;
}

/** The exports of `entry`, loaded in the sandbox once per entry. */
function sandboxEntry(sandbox, entry) {
  let exports = MapPrototypeGet(sandbox.entries, entry);
  if (exports === undefined) {
    exports = (async () => {
      await sandbox.ready;
      return exportMap(await request(sandbox, { load: entry }, undefined));
    })();
    MapPrototypeSet(sandbox.entries, entry, exports);
  }
  return exports;
}

function exportMap(list) {
  const map = new SafeMap();
  for (let i = 0; i < list.length; i++) {
    const { 0: name, 1: kind, 2: payload } = list[i];
    MapPrototypeSet(map, name, {
      kind,
      value: kind === "value" ? payload : undefined,
      what: kind === "unsupported"
        ? stringOr(payload, "an export that can't cross")
        : undefined,
    });
  }
  return map;
}

function unsupportedExport(rule, entry, name, what) {
  return new TypeError(
    `Cannot import "${name}" from "${entry}": it is ${what}, which can't leave the sandbox of isolate["${rule}"]. A sandboxed package can only export functions and classes (called async, through handles) and constants`,
  );
}

// Starts the sandbox of `rule` (once per isolate), loads `entry` in it (once
// per entry), and returns the bindings of `named` then `implicit`, in that
// order. `named` are the exports the importer names; `implicit` are the
// others a namespace import sees. Either way an export the sandbox can't
// hand over is an error at the import, naming it. Every importer gets the
// same stand-ins. `sync` is the rule's `"sync"`. Either way the import waits
// for the worker to start and the entry to load, so no call comes first.
async function startSandbox(rule, entry, named, implicit, sync, lazy) {
  if (lazy === true) return lazyBindings(rule, entry, named, implicit, sync);
  const sandbox = sandboxWorker(rule, sync);
  const exports = await sandboxEntry(sandbox, entry);
  const bindings = [];
  for (let i = 0; i < named.length; i++) {
    const name = named[i];
    const info = MapPrototypeGet(exports, name);
    if (info === undefined) {
      throw new SyntaxError(
        `The requested module "${entry}" does not provide an export named "${name}"`,
      );
    }
    if (info.kind === "unsupported") {
      throw unsupportedExport(rule, entry, name, info.what);
    }
    ArrayPrototypePush(bindings, info.value);
  }
  for (let i = 0; i < implicit.length; i++) {
    const name = implicit[i];
    const info = MapPrototypeGet(exports, name);
    if (info === undefined || info.kind === "unsupported") {
      throw new TypeError(
        `${
          unsupportedExport(rule, entry, name, info?.what ?? "missing").message
        }. A namespace import leaves out the exports that can't cross only when their kind shows in the source; this one's shows only when the sandbox runs, so import the exports you use by name`,
      );
    }
    ArrayPrototypePush(bindings, info.value);
  }
  return bindings;
}

// --- Lazy start (a rule with `"lazy": true`; Ende only) ---
//
// The import binds each export to a stand-in function and starts nothing;
// the first call starts the worker, loads the entry and calls the export it
// finds there. Rust only allows this when every binding the importer takes
// is a function (`proxy_module`), so a stand-in can be made before the
// sandbox runs. Permissions, pins and the grant are decided as for any
// sandbox (the worker is chained to the app's permissions when it starts,
// so the app's revokes before the first call apply); only the worker start
// and the entry load move.

/** rule + entry -> { rule, entry, sync, stubs, exports, loaded, failure } */
const lazyEntries = new SafeMap();

function lazyEntry(rule, entry, sync) {
  const key = `${rule}\u0000${entry}`;
  let lazy = MapPrototypeGet(lazyEntries, key);
  if (lazy === undefined) {
    lazy = {
      rule,
      entry,
      sync,
      /** name -> the stand-in function every importer gets */
      stubs: new SafeMap(),
      /** async: Promise of the entry's exports, once started */
      exports: undefined,
      /** sync: the entry's exports, once loaded */
      loaded: undefined,
      /** sync: why the start or the load failed, for every later call */
      failure: undefined,
    };
    MapPrototypeSet(lazyEntries, key, lazy);
  }
  return lazy;
}

function lazyBindings(rule, entry, named, implicit, sync) {
  const lazy = lazyEntry(rule, entry, sync);
  const bindings = [];
  for (let i = 0; i < named.length; i++) {
    ArrayPrototypePush(bindings, lazyStub(lazy, named[i]));
  }
  for (let i = 0; i < implicit.length; i++) {
    ArrayPrototypePush(bindings, lazyStub(lazy, implicit[i]));
  }
  return bindings;
}

// The stand-in of export `name`: one per export, so every importer gets the
// same function. It is named after the export and has length 0 (the real
// function's name and length aren't known before the sandbox loads). It
// counts as the app's own code, like the other stand-ins: it only calls
// into the sandbox.
function lazyStub(lazy, name) {
  let stub = MapPrototypeGet(lazy.stubs, name);
  if (stub === undefined) {
    stub = (...args) => lazyCall(lazy, name, args);
    ObjectDefineProperty(stub, "name", {
      __proto__: null,
      value: name,
      configurable: true,
    });
    standInMethods.add(stub);
    MapPrototypeSet(lazy.stubs, name, stub);
  }
  return stub;
}

function lazyCall(lazy, name, args) {
  if (lazy.sync) {
    const exports = lazyLoadSync(lazy);
    return ReflectApply(lazyFunction(lazy, exports, name), undefined, args);
  }
  // The arguments are sent once the sandbox is up, a tick after the call.
  if (lazy.exports === undefined) {
    lazy.exports = (async () => {
      const sandbox = sandboxWorker(lazy.rule, false);
      return await sandboxEntry(sandbox, lazy.entry);
    })();
  }
  return PromisePrototypeThen(
    lazy.exports,
    (exports) =>
      ReflectApply(lazyFunction(lazy, exports, name), undefined, args),
  );
}

// Starts the worker and loads the entry, blocking this thread, as a sync
// call does (the messages are the same ones, see `requestSync`). A failure
// is kept, so every later call fails with it.
function lazyLoadSync(lazy) {
  if (lazy.failure !== undefined) throw lazy.failure;
  if (lazy.loaded !== undefined) return lazy.loaded;
  try {
    const sandbox = sandboxWorker(lazy.rule, true);
    // Nothing awaits `ready` here: a worker that fails to start mustn't
    // leave a rejection nobody handles.
    PromisePrototypeThen(sandbox.ready, undefined, () => {});
    while (!sandbox.started) {
      const data = sandbox.waitForMessage();
      if (sandbox.failure !== undefined) throw sandbox.failure;
      if (data !== null && typeof data === "object") {
        handleWhileWaiting(sandbox, data);
      }
    }
    lazy.loaded = exportMap(
      requestSync(sandbox, { load: lazy.entry }, undefined),
    );
    return lazy.loaded;
  } catch (error) {
    lazy.failure = error;
    throw error;
  }
}

// The function export `name` really is, from the sandbox's `exports`.
function lazyFunction(lazy, exports, name) {
  const info = MapPrototypeGet(exports, name);
  if (info === undefined) {
    throw new SyntaxError(
      `The requested module "${lazy.entry}" does not provide an export named "${name}"`,
    );
  }
  if (info.kind === "unsupported") {
    throw unsupportedExport(lazy.rule, lazy.entry, name, info.what);
  }
  if (handleOwners.get(info.value)?.kind !== "function") {
    throw new TypeError(
      `Cannot call "${name}" of "${lazy.entry}": isolate["${lazy.rule}"] has "lazy": true, which only gives functions, and this export turned out not to be one when the sandbox loaded`,
    );
  }
  return info.value;
}

// --- The sandbox's side ---

// Why constant `value` can't be snapshotted, if it can't: a host object, or
// a getter or setter in what would be copied (a snapshot of one would go
// stale). Functions and objects with methods cross as handles.
function notCopyable(value, seen = new SafeSet()) {
  if (
    value === null || typeof value !== "object" || SetPrototypeHas(seen, value)
  ) {
    return undefined;
  }
  SetPrototypeAdd(seen, value);
  if (value[core.hostObjectBrand] !== undefined) return "a host object";
  const shared = sharedMemory(value);
  if (shared !== undefined) return shared;
  let reason;
  if (core.isMap(value)) {
    MapPrototypeForEach(value, (item, key) => {
      reason ??= notCopyable(key, seen) ?? notCopyable(item, seen);
    });
    return reason;
  }
  if (core.isSet(value)) {
    SetPrototypeForEach(value, (item) => {
      reason ??= notCopyable(item, seen);
    });
    return reason;
  }
  if (isLeaf(value)) return undefined;
  const keys = ObjectKeys(value);
  for (let i = 0; i < keys.length; i++) {
    const descriptor = ObjectGetOwnPropertyDescriptor(value, keys[i]);
    if (descriptor === undefined) continue;
    if (!ObjectHasOwn(descriptor, "value")) {
      return `a value with a getter or setter ("${keys[i]}")`;
    }
    reason = notCopyable(descriptor.value, seen);
    if (reason !== undefined) return reason;
  }
  return undefined;
}

function exportKind(name, value) {
  if (name === "then") return ["unsupported", THEN_EXPORT];
  if (typeof value === "function") return ["value", value];
  const reason = notCopyable(value);
  if (reason !== undefined) return ["unsupported", reason];
  if (!needsHandles(value)) {
    try {
      structuredClone(value);
    } catch {
      return ["unsupported", "a value that can't be structured-cloned"];
    }
  }
  return ["value", value];
}

// Each export of `entry`, as [name, "value", value] (a function or class
// crosses as a handle, a constant as a snapshot) or [name, "unsupported",
// why]. `load(entry)` resolves to a module whose `ns` is the entry's
// namespace: awaiting the namespace itself would call a `then` it exports.
async function loadExports(load, entry) {
  if (typeof entry !== "string") throw new TypeError("Invalid entry");
  const namespace = (await load(entry)).ns;
  const names = ObjectKeys(namespace);
  const list = [];
  for (let i = 0; i < names.length; i++) {
    const name = names[i];
    const kind = exportKind(name, namespace[name]);
    ArrayPrototypePush(list, [name, kind[0], kind[1]]);
  }
  return list;
}

/** The rule of the sandbox this worker serves, once it does. */
let serving;

// Serves the app (or the outer sandbox) from a sandbox's worker: called
// once, by the harness, before any sandboxed code runs (see `loadExports`
// for `load`). It runs in the sandbox's own realm, so
// sandboxed code could tamper with it, but only to its own detriment: what
// it sends is still only messages.
function serveSandbox(rule, load) {
  const post = globalThis.postMessage;
  if (serving !== undefined || typeof post !== "function") {
    throw new TypeError("Only a sandbox's worker serves its sandbox, once");
  }
  serving = String(rule);
  const connection = createConnection(
    `isolate["${rule}"]`,
    (message, transfer) => ReflectApply(post, globalThis, [message, transfer]),
  );
  globalThis.addEventListener(
    "message",
    (event) => receive(connection, event.data, load),
  );
  ReflectApply(post, globalThis, [{ ready: true }]);
}

return {
  Worker,
  // Frozen: user code reaches both through `Ende[Ende.internal]`, and the
  // proxy modules read `start` and `call` from them. (Ende only.)
  extensions: ObjectFreeze({
    __proto__: null,
    start: startExtension,
    call: callExtension,
  }),
  sandboxes: ObjectFreeze({
    __proto__: null,
    start: startSandbox,
    serve: serveSandbox,
  }),
};
})();
