// Copyright 2018-2026 the Deno authors. MIT license.

import { core, primordials } from "ext:core/mod.js";
import {
  op_bootstrap_language,
  op_bootstrap_numcpus,
  op_bootstrap_user_agent,
} from "ext:core/ops";
import {
  readonlyGlobalAttribute,
  workerSelfDescriptor,
} from "ext:runtime/98_global_scope_shared.js";
const {
  ObjectDefineProperties,
  ObjectDefineProperty,
  ObjectGetOwnPropertyDescriptor,
  ObjectHasOwn,
  ObjectPrototypeIsPrototypeOf,
  SafeArrayIterator,
  StringPrototypeSlice,
  StringPrototypeToUpperCase,
  SymbolFor,
  SymbolToStringTag,
} = primordials;

const event = core.loadExtScript("ext:ende_web/02_event.js");
const location = core.loadExtScript("ext:ende_web/12_location.js");
const console = core.loadExtScript("ext:ende_web/01_console.js");
const webidl = core.loadExtScript("ext:ende_webidl/00_webidl.js");
const globalInterfaces = core.loadExtScript(
  "ext:ende_web/04_global_interfaces.js",
);
const loadLocks = core.createLazyLoader("ext:ende_web/locks.js");
const { loadWebGPU } = core.loadExtScript("ext:ende_webgpu/00_init.js");
import {
  NavigatorUAData,
  navigatorUAData,
} from "ext:runtime/97_navigator_user_agent_data.js";

/**
 * @param {string} arch
 * @param {string} platform
 * @returns {string}
 */
function getNavigatorPlatform(arch, platform) {
  switch (platform) {
    case "darwin":
      // On macOS, modern browsers return 'MacIntel' even if running on Apple Silicon.
      return "MacIntel";

    case "windows":
      // On Windows, modern browsers return 'Win32' even if running on a 64-bit version of Windows.
      // https://developer.mozilla.org/en-US/docs/Web/API/Navigator/platform#usage_notes
      return "Win32";

    case "linux":
      return `Linux ${arch}`;

    case "freebsd":
      if (arch === "x86_64") {
        return "FreeBSD amd64";
      }
      return `FreeBSD ${arch}`;

    case "solaris":
      return `SunOS ${arch}`;

    case "aix":
      return "AIX";

    default:
      return `${StringPrototypeToUpperCase(platform[0])}${
        StringPrototypeSlice(platform, 1)
      } ${arch}`;
  }
}

function memoizeLazy(f) {
  let v_ = null;
  return () => {
    if (v_ === null) {
      v_ = f();
    }
    return v_;
  };
}

const numCpus = memoizeLazy(() => op_bootstrap_numcpus());
const userAgent = memoizeLazy(() => op_bootstrap_user_agent());
const language = memoizeLazy(() => op_bootstrap_language());
const platform = memoizeLazy(() =>
  getNavigatorPlatform(core.build.arch, core.build.os)
);

class WorkerNavigator {
  constructor() {
    webidl.illegalConstructor();
  }

  [SymbolFor("Deno.privateCustomInspect")](inspect, inspectOptions) {
    return inspect(
      console.createFilteredInspectProxy({
        object: this,
        evaluate: ObjectPrototypeIsPrototypeOf(WorkerNavigatorPrototype, this),
        keys: [
          "hardwareConcurrency",
          "userAgent",
          "language",
          "languages",
          "platform",
          "userAgentData",
        ],
      }),
      inspectOptions,
    );
  }
}

const workerNavigator = webidl.createBranded(WorkerNavigator);

// (Ende only.) Like Web IDL attribute accessors, the getters are named
// "get <name>".
ObjectDefineProperties(WorkerNavigator.prototype, {
  gpu: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get gpu() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        const webgpu = loadWebGPU();
        webgpu.initGPU();
        return webgpu.gpu;
      },
    }, "gpu"),
    configurable: true,
    enumerable: true,
  },
  hardwareConcurrency: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get hardwareConcurrency() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return numCpus();
      },
    }, "hardwareConcurrency"),
    configurable: true,
    enumerable: true,
  },
  userAgent: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get userAgent() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return userAgent();
      },
    }, "userAgent"),
    configurable: true,
    enumerable: true,
  },
  language: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get language() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return language();
      },
    }, "language"),
    configurable: true,
    enumerable: true,
  },
  languages: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get languages() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return [language()];
      },
    }, "languages"),
    configurable: true,
    enumerable: true,
  },
  locks: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get locks() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return loadLocks().locks;
      },
    }, "locks"),
    configurable: true,
    enumerable: true,
  },
  platform: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get platform() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return platform();
      },
    }, "platform"),
    configurable: true,
    enumerable: true,
  },
  userAgentData: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get userAgentData() {
        webidl.assertBranded(this, WorkerNavigatorPrototype);
        return navigatorUAData;
      },
    }, "userAgentData"),
    configurable: true,
    enumerable: true,
  },
});
const WorkerNavigatorPrototype = WorkerNavigator.prototype;
ObjectDefineProperty(WorkerNavigatorPrototype, SymbolToStringTag, {
  __proto__: null,
  value: "WorkerNavigator",
  writable: false,
  enumerable: false,
  configurable: true,
});

const workerRuntimeGlobalProperties = {
  WorkerLocation: location.workerLocationConstructorDescriptor,
  WorkerGlobalScope: globalInterfaces.workerGlobalScopeConstructorDescriptor,
  DedicatedWorkerGlobalScope:
    globalInterfaces.dedicatedWorkerGlobalScopeConstructorDescriptor,
  WorkerNavigator: core.propNonEnumerable(WorkerNavigator),
  NavigatorUAData: core.propNonEnumerable(NavigatorUAData),
};

// (Ende only.) Web IDL puts the attributes of WorkerGlobalScope, and of the
// WindowOrWorkerGlobalScope mixin it includes, on WorkerGlobalScope.prototype:
// only DedicatedWorkerGlobalScope, the global object's own interface, is
// [Global]. Their getters still require the global object as receiver.
const workerGlobalScopeAttributes = {
  location: location.workerLocationDescriptor,
  navigator: readonlyGlobalAttribute("navigator", () => workerNavigator),
  self: workerSelfDescriptor,
};

// The members of WorkerGlobalScope and of the WindowOrWorkerGlobalScope mixin
// that the snapshot, shared with the main runtime, or the worker bootstrap
// puts on the global object. `importScripts` is only there with testing
// features enabled.
const globalWorkerGlobalScopeMembers = [
  "atob",
  "btoa",
  "caches",
  "clearInterval",
  "clearTimeout",
  "createImageBitmap",
  "crossOriginIsolated",
  "crypto",
  "fetch",
  "importScripts",
  "isSecureContext",
  "onerror",
  "onlanguagechange",
  "onoffline",
  "ononline",
  "onrejectionhandled",
  "onunhandledrejection",
  "origin",
  "performance",
  "queueMicrotask",
  "reportError",
  "setInterval",
  "setTimeout",
  "structuredClone",
];

// Removes an own property of the global object, returning its descriptor.
// V8 keeps its native `queueMicrotask` as a second own property under Ende's
// (see libs/core/01_core.js), so this deletes until none is left.
function takeGlobalProperty(name) {
  const descriptor = ObjectGetOwnPropertyDescriptor(globalThis, name);
  while (ObjectHasOwn(globalThis, name)) {
    delete globalThis[name];
  }
  return descriptor;
}

// Moves the members of WorkerGlobalScope and of the WindowOrWorkerGlobalScope
// mixin from the global object to WorkerGlobalScope.prototype, where Web IDL
// puts them: only DedicatedWorkerGlobalScope, the global object's own
// interface, is [Global]. Runs when a worker starts, before its code, after
// any of them were removed, and before the global object gets its prototype.
function installWorkerGlobalScopeMembers() {
  event.defineEventHandler(globalThis, "error", undefined, true);
  event.defineEventHandler(globalThis, "languagechange");
  event.defineEventHandler(globalThis, "offline");
  event.defineEventHandler(globalThis, "online");
  // The capture looks for the native function on the global object.
  core.ensureNativeQueueMicrotask();

  const prototype = globalInterfaces.WorkerGlobalScope.prototype;
  ObjectDefineProperties(prototype, workerGlobalScopeAttributes);
  for (const name of new SafeArrayIterator(globalWorkerGlobalScopeMembers)) {
    const descriptor = takeGlobalProperty(name);
    if (descriptor === undefined) continue;
    ObjectDefineProperty(prototype, name, descriptor);
  }
}

// Not [Serializable]: structuredClone throws a DataCloneError.
{
  const { markNotSerializable } = core.loadExtScript(
    "ext:ende_web/13_message_port.js",
  );
  markNotSerializable(WorkerNavigator.prototype);
}

export { installWorkerGlobalScopeMembers, workerRuntimeGlobalProperties };
