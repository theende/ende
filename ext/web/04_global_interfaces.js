// Copyright 2018-2026 the Deno authors. MIT license.

// @ts-check
/// <reference path="../../core/internal.d.ts" />

(function () {
const { core, primordials } = __bootstrap;
const {
  ObjectDefineProperty,
  ObjectGetOwnPropertyDescriptor,
  ObjectGetPrototypeOf,
  ObjectPrototype,
  ObjectSetPrototypeOf,
  ReflectDeleteProperty,
  ReflectOwnKeys,
  SafeArrayIterator,
  Symbol,
  SymbolToStringTag,
  TypeError,
} = primordials;
const { EventTarget } = core.loadExtScript("ext:ende_web/02_event.js");

const illegalConstructorKey = Symbol("illegalConstructorKey");

// (Ende only.) Window and DedicatedWorkerGlobalScope, the interfaces of the
// global object, are functions rather than classes, so that bootstrap can
// give them the global object's own prototype as their `prototype` (see
// installGlobalPrototype). They inherit like a subclass would.
function Window() {
  throw new TypeError("Illegal constructor");
}
ObjectSetPrototypeOf(Window, EventTarget);
ObjectSetPrototypeOf(Window.prototype, EventTarget.prototype);

class WorkerGlobalScope extends EventTarget {
  constructor(key = null) {
    if (key != illegalConstructorKey) {
      throw new TypeError("Illegal constructor");
    }
    super();
  }
}

function DedicatedWorkerGlobalScope() {
  throw new TypeError("Illegal constructor");
}
ObjectSetPrototypeOf(DedicatedWorkerGlobalScope, WorkerGlobalScope);
ObjectSetPrototypeOf(
  DedicatedWorkerGlobalScope.prototype,
  WorkerGlobalScope.prototype,
);

// Web IDL makes the toStringTag of an interface prototype a data property.
for (
  const iface of new SafeArrayIterator([
    Window,
    WorkerGlobalScope,
    DedicatedWorkerGlobalScope,
  ])
) {
  ObjectDefineProperty(iface.prototype, SymbolToStringTag, {
    __proto__: null,
    value: iface.name,
    writable: false,
    enumerable: false,
    configurable: true,
  });
}

// (Ende only.) The global object is an immutable prototype exotic object (see
// create_context in libs/core/runtime/jsruntime.rs), so bootstrap can't give
// it `iface.prototype` as its prototype. Instead the prototype it already has
// becomes the interface prototype object of `iface`, the global object's
// interface: it gets the members of `iface.prototype` and its prototype, and
// becomes `iface.prototype`. If its prototype is Object.prototype itself, as
// an engine may make it, it gets `iface.prototype` as before; that only works
// where the global object's prototype can change (the QuickJS build).
function installGlobalPrototype(iface) {
  let prototype = ObjectGetPrototypeOf(globalThis);
  if (prototype === ObjectPrototype) {
    prototype = iface.prototype;
    ObjectSetPrototypeOf(globalThis, prototype);
  } else {
    for (const key of new SafeArrayIterator(ReflectOwnKeys(prototype))) {
      ReflectDeleteProperty(prototype, key);
    }
    for (
      const key of new SafeArrayIterator(ReflectOwnKeys(iface.prototype))
    ) {
      ObjectDefineProperty(
        prototype,
        key,
        ObjectGetOwnPropertyDescriptor(iface.prototype, key),
      );
    }
    ObjectSetPrototypeOf(prototype, ObjectGetPrototypeOf(iface.prototype));
  }
  // Web IDL: an interface object's `prototype` isn't writable.
  ObjectDefineProperty(iface, "prototype", {
    __proto__: null,
    value: prototype,
    writable: false,
  });
}

const dedicatedWorkerGlobalScopeConstructorDescriptor = {
  __proto__: null,
  configurable: true,
  enumerable: false,
  value: DedicatedWorkerGlobalScope,
  writable: true,
};

const windowConstructorDescriptor = {
  __proto__: null,
  configurable: true,
  enumerable: false,
  value: Window,
  writable: true,
};

const workerGlobalScopeConstructorDescriptor = {
  __proto__: null,
  configurable: true,
  enumerable: false,
  value: WorkerGlobalScope,
  writable: true,
};

return {
  DedicatedWorkerGlobalScope,
  installGlobalPrototype,
  dedicatedWorkerGlobalScopeConstructorDescriptor,
  Window,
  windowConstructorDescriptor,
  WorkerGlobalScope,
  workerGlobalScopeConstructorDescriptor,
};
})();
