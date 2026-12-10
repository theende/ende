// Copyright 2018-2026 the Deno authors. MIT license.

import { core, primordials } from "ext:core/mod.js";
import {
  op_bootstrap_language,
  op_bootstrap_numcpus,
  op_bootstrap_user_agent,
} from "ext:core/ops";
import {
  assertGlobalReceiver,
  globalOperation,
  readonlyGlobalAttribute,
  windowSelfDescriptor,
} from "ext:runtime/98_global_scope_shared.js";
const {
  ObjectDefineProperties,
  ObjectGetOwnPropertyDescriptor,
  ObjectPrototypeIsPrototypeOf,
  SymbolFor,
  StringPrototypeToUpperCase,
  StringPrototypeSlice,
  ObjectDefineProperty,
  SymbolToStringTag,
} = primordials;

const location = core.loadExtScript("ext:ende_web/12_location.js");
const console = core.loadExtScript("ext:ende_web/01_console.js");
const webidl = core.loadExtScript("ext:ende_webidl/00_webidl.js");
const globalInterfaces = core.loadExtScript(
  "ext:ende_web/04_global_interfaces.js",
);
const loadLocks = core.createLazyLoader("ext:ende_web/locks.js");
import {
  NavigatorUAData,
  navigatorUAData,
} from "ext:runtime/97_navigator_user_agent_data.js";
// `localStorage`, `sessionStorage`, `Storage`, `alert`/`confirm`/`prompt`,
// and `navigator.gpu` are rarely accessed on the cold-start path. Their
// implementations come from `lazy_loaded_js` polyfills that we don't want
// to evaluate at snapshot build time. The descriptor entries below resolve
// each polyfill on first read.
let _webStorage;
const lazyWebStorage = () =>
  _webStorage ??
    (_webStorage = core.loadExtScript("ext:ende_webstorage/01_webstorage.js"));
let _prompt;
const lazyPrompt = () =>
  _prompt ?? (_prompt = core.loadExtScript("ext:runtime/41_prompt.js"));
let _webgpu;
const lazyWebGPU = () =>
  (_webgpu ??
    (_webgpu = core.loadExtScript("ext:ende_webgpu/00_init.js"))).loadWebGPU();
function loadWebGPU() {
  return lazyWebGPU();
}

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

class Navigator {
  constructor() {
    webidl.illegalConstructor();
  }

  [SymbolFor("Deno.privateCustomInspect")](inspect, inspectOptions) {
    return inspect(
      console.createFilteredInspectProxy({
        object: this,
        evaluate: ObjectPrototypeIsPrototypeOf(NavigatorPrototype, this),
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

const navigator = webidl.createBranded(Navigator);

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

// (Ende only.) Like Web IDL attribute accessors, the getters are named
// "get <name>".
ObjectDefineProperties(Navigator.prototype, {
  gpu: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get gpu() {
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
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
        webidl.assertBranded(this, NavigatorPrototype);
        return navigatorUAData;
      },
    }, "userAgentData"),
    configurable: true,
    enumerable: true,
  },
});
const NavigatorPrototype = Navigator.prototype;
ObjectDefineProperty(NavigatorPrototype, SymbolToStringTag, {
  __proto__: null,
  value: "Navigator",
  writable: false,
  enumerable: false,
  configurable: true,
});

// (Ende only.) Window's `name`, a Web IDL attribute of the global object. It
// only stores the string: Ende has no browsing context to name. Empty string
// matches what browsers do for a new window.
let windowName = "";
const windowNameDescriptor = {
  __proto__: null,
  ...ObjectGetOwnPropertyDescriptor({
    get name() {
      assertGlobalReceiver(this);
      return windowName;
    },
    set name(value) {
      assertGlobalReceiver(this);
      const prefix = "Failed to set 'name' on 'Window'";
      webidl.requiredArguments(arguments.length, 1, prefix);
      windowName = webidl.converters.DOMString(value, prefix, "Value");
    },
  }, "name"),
};

const mainRuntimeGlobalProperties = {
  Location: location.locationConstructorDescriptor,
  location: location.locationDescriptor,
  Window: globalInterfaces.windowConstructorDescriptor,
  self: windowSelfDescriptor,
  name: windowNameDescriptor,
  Navigator: core.propNonEnumerable(Navigator),
  navigator: readonlyGlobalAttribute("navigator", () => navigator),
  NavigatorUAData: core.propNonEnumerable(NavigatorUAData),
  // (Ende only.) Data properties, which check their receiver, though the
  // implementation loads lazily.
  alert: core.propWritable(
    globalOperation("alert", 0, false, () => lazyPrompt().alert),
  ),
  confirm: core.propWritable(
    globalOperation("confirm", 0, false, () => lazyPrompt().confirm),
  ),
  prompt: core.propWritable(
    globalOperation("prompt", 0, false, () => lazyPrompt().prompt),
  ),
  localStorage: readonlyGlobalAttribute(
    "localStorage",
    () => lazyWebStorage().localStorage(),
  ),
  sessionStorage: readonlyGlobalAttribute(
    "sessionStorage",
    () => lazyWebStorage().sessionStorage(),
  ),
  Storage: core.propNonEnumerableLazyLoaded((w) => w.Storage, lazyWebStorage),
};

// Not [Serializable]: structuredClone throws a DataCloneError.
{
  const { markNotSerializable } = core.loadExtScript(
    "ext:ende_web/13_message_port.js",
  );
  markNotSerializable(Navigator.prototype);
}

export { mainRuntimeGlobalProperties, memoizeLazy };
