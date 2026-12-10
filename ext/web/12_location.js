// Copyright 2018-2026 the Deno authors. MIT license.

/// <reference path="../../core/internal.d.ts" />

(function () {
const { core, primordials } = __bootstrap;
const {
  Error,
  ObjectDefineProperties,
  ObjectGetOwnPropertyDescriptor,
  SafeWeakMap,
  Symbol,
  SymbolFor,
  SymbolToStringTag,
  TypeError,
  WeakMapPrototypeGet,
  WeakMapPrototypeSet,
} = primordials;

const { URL } = core.loadExtScript("ext:ende_web/00_url.js");
const { DOMException } = core.loadExtScript("ext:ende_web/01_dom_exception.js");

const locationConstructorKey = Symbol("locationConstructorKey");

// The differences between the definitions of `Location` and `WorkerLocation`
// are because of the `LegacyUnforgeable` attribute only specified upon
// `Location`'s properties. See:
// - https://html.spec.whatwg.org/multipage/history.html#the-location-interface
// - https://heycam.github.io/webidl/#LegacyUnforgeable
class Location {
  constructor(href = null, key = null) {
    if (key != locationConstructorKey) {
      throw new TypeError("Illegal constructor");
    }
    const url = new URL(href);
    url.username = "";
    url.password = "";
    // [LegacyUnforgeable] members: own, non-configurable properties of the
    // instance. (Ende only.) Like Web IDL members, the getters and setters are
    // named "get <name>" and "set <name>", and the operations are methods, so
    // they aren't constructors.
    ObjectDefineProperties(this, {
      hash: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get hash() {
            return url.hash;
          },
          set hash(_value) {
            throw new DOMException(
              `Cannot set "location.hash"`,
              "NotSupportedError",
            );
          },
        }, "hash"),
        enumerable: true,
        configurable: false,
      },
      host: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get host() {
            return url.host;
          },
          set host(_value) {
            throw new DOMException(
              `Cannot set "location.host"`,
              "NotSupportedError",
            );
          },
        }, "host"),
        enumerable: true,
        configurable: false,
      },
      hostname: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get hostname() {
            return url.hostname;
          },
          set hostname(_value) {
            throw new DOMException(
              `Cannot set "location.hostname"`,
              "NotSupportedError",
            );
          },
        }, "hostname"),
        enumerable: true,
        configurable: false,
      },
      href: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get href() {
            return url.href;
          },
          set href(_value) {
            throw new DOMException(
              `Cannot set "location.href"`,
              "NotSupportedError",
            );
          },
        }, "href"),
        enumerable: true,
        configurable: false,
      },
      origin: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get origin() {
            return url.origin;
          },
        }, "origin"),
        enumerable: true,
        configurable: false,
      },
      pathname: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get pathname() {
            return url.pathname;
          },
          set pathname(_value) {
            throw new DOMException(
              `Cannot set "location.pathname"`,
              "NotSupportedError",
            );
          },
        }, "pathname"),
        enumerable: true,
        configurable: false,
      },
      port: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get port() {
            return url.port;
          },
          set port(_value) {
            throw new DOMException(
              `Cannot set "location.port"`,
              "NotSupportedError",
            );
          },
        }, "port"),
        enumerable: true,
        configurable: false,
      },
      protocol: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get protocol() {
            return url.protocol;
          },
          set protocol(_value) {
            throw new DOMException(
              `Cannot set "location.protocol"`,
              "NotSupportedError",
            );
          },
        }, "protocol"),
        enumerable: true,
        configurable: false,
      },
      search: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get search() {
            return url.search;
          },
          set search(_value) {
            throw new DOMException(
              `Cannot set "location.search"`,
              "NotSupportedError",
            );
          },
        }, "search"),
        enumerable: true,
        configurable: false,
      },
      ancestorOrigins: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          get ancestorOrigins() {
            // TODO(nayeemrmn): Replace with a `DOMStringList` instance.
            return {
              length: 0,
              item: () => null,
              contains: () => false,
            };
          },
        }, "ancestorOrigins"),
        enumerable: true,
        configurable: false,
      },
      assign: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          assign() {
            throw new DOMException(
              `Cannot call "location.assign()"`,
              "NotSupportedError",
            );
          },
        }, "assign"),
        writable: false,
        enumerable: true,
        configurable: false,
      },
      reload: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          reload() {
            throw new DOMException(
              `Cannot call "location.reload()"`,
              "NotSupportedError",
            );
          },
        }, "reload"),
        writable: false,
        enumerable: true,
        configurable: false,
      },
      replace: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          replace() {
            throw new DOMException(
              `Cannot call "location.replace()"`,
              "NotSupportedError",
            );
          },
        }, "replace"),
        writable: false,
        enumerable: true,
        configurable: false,
      },
      toString: {
        __proto__: null,
        ...ObjectGetOwnPropertyDescriptor({
          toString() {
            return url.href;
          },
        }, "toString"),
        writable: false,
        enumerable: true,
        configurable: false,
      },
      [SymbolFor("Deno.privateCustomInspect")]: {
        __proto__: null,
        value: function (inspect, inspectOptions) {
          return `${this.constructor.name} ${
            inspect({
              hash: this.hash,
              host: this.host,
              hostname: this.hostname,
              href: this.href,
              origin: this.origin,
              pathname: this.pathname,
              port: this.port,
              protocol: this.protocol,
              search: this.search,
            }, inspectOptions)
          }`;
        },
      },
    });
  }
}

ObjectDefineProperties(Location.prototype, {
  [SymbolToStringTag]: {
    __proto__: null,
    value: "Location",
    configurable: true,
  },
});

const workerLocationUrls = new SafeWeakMap();

class WorkerLocation {
  constructor(href = null, key = null) {
    if (key != locationConstructorKey) {
      throw new TypeError("Illegal constructor");
    }
    const url = new URL(href);
    url.username = "";
    url.password = "";
    WeakMapPrototypeSet(workerLocationUrls, this, url);
  }
}

// (Ende only.) Like Web IDL members, the getters are named "get <name>", and
// toString is a method, so it isn't a constructor.
ObjectDefineProperties(WorkerLocation.prototype, {
  hash: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get hash() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.hash;
      },
    }, "hash"),
    configurable: true,
    enumerable: true,
  },
  host: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get host() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.host;
      },
    }, "host"),
    configurable: true,
    enumerable: true,
  },
  hostname: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get hostname() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.hostname;
      },
    }, "hostname"),
    configurable: true,
    enumerable: true,
  },
  href: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get href() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.href;
      },
    }, "href"),
    configurable: true,
    enumerable: true,
  },
  origin: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get origin() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.origin;
      },
    }, "origin"),
    configurable: true,
    enumerable: true,
  },
  pathname: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get pathname() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.pathname;
      },
    }, "pathname"),
    configurable: true,
    enumerable: true,
  },
  port: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get port() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.port;
      },
    }, "port"),
    configurable: true,
    enumerable: true,
  },
  protocol: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get protocol() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.protocol;
      },
    }, "protocol"),
    configurable: true,
    enumerable: true,
  },
  search: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get search() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.search;
      },
    }, "search"),
    configurable: true,
    enumerable: true,
  },
  toString: {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      toString() {
        const url = WeakMapPrototypeGet(workerLocationUrls, this);
        if (url == null) {
          throw new TypeError("Illegal invocation");
        }
        return url.href;
      },
    }, "toString"),
    configurable: true,
    enumerable: true,
    writable: true,
  },
  [SymbolToStringTag]: {
    __proto__: null,
    value: "WorkerLocation",
    configurable: true,
  },
  [SymbolFor("Deno.privateCustomInspect")]: {
    __proto__: null,
    value: function (inspect, inspectOptions) {
      // A prototype or `Object.create(WorkerLocation.prototype)` has no URL.
      if (WeakMapPrototypeGet(workerLocationUrls, this) == null) {
        return `${this.constructor.name} ${inspect({}, inspectOptions)}`;
      }
      return `${this.constructor.name} ${
        inspect({
          hash: this.hash,
          host: this.host,
          hostname: this.hostname,
          href: this.href,
          origin: this.origin,
          pathname: this.pathname,
          port: this.port,
          protocol: this.protocol,
          search: this.search,
        }, inspectOptions)
      }`;
    },
  },
});

let location = undefined;
let workerLocation = undefined;

function setLocationHref(href) {
  location = new Location(href, locationConstructorKey);
  workerLocation = new WorkerLocation(href, locationConstructorKey);
}

function getLocationHref() {
  return location?.href;
}

const locationConstructorDescriptor = {
  __proto__: null,
  value: Location,
  configurable: true,
  writable: true,
};

const workerLocationConstructorDescriptor = {
  __proto__: null,
  value: WorkerLocation,
  configurable: true,
  writable: true,
};

// Like any Web IDL attribute getter of the global object, the `location`
// getters reject a receiver that isn't the global object.
function assertGlobalReceiver(receiver) {
  if (receiver !== undefined && receiver !== null && receiver !== globalThis) {
    throw new TypeError("Illegal invocation");
  }
}

// (Ende only.) As Web IDL specifies for `location` of Window, which is
// [PutForwards=href, LegacyUnforgeable]: the accessors are named "get location"
// and "set location", the property isn't configurable, and assigning to it
// assigns to `location.href`, which Ende doesn't support.
const locationDescriptor = {
  __proto__: null,
  ...ObjectGetOwnPropertyDescriptor({
    get location() {
      assertGlobalReceiver(this);
      return location;
    },
    set location(value) {
      assertGlobalReceiver(this);
      location.href = value;
    },
  }, "location"),
  configurable: false,
};
// (Ende only.) `location` of WorkerGlobalScope is readonly: the getter is
// named "get location" and there is no setter.
const workerLocationDescriptor = {
  __proto__: null,
  ...ObjectGetOwnPropertyDescriptor({
    get location() {
      assertGlobalReceiver(this);
      if (workerLocation == null) {
        throw new Error(
          `Assertion: "globalThis.location" must be defined in a worker`,
        );
      }
      return workerLocation;
    },
  }, "location"),
};

// Not [Serializable]: structuredClone throws a DataCloneError.
{
  const { markNotSerializable } = core.loadExtScript(
    "ext:ende_web/13_message_port.js",
  );
  markNotSerializable(Location.prototype);
  markNotSerializable(WorkerLocation.prototype);
}

return {
  getLocationHref,
  locationConstructorDescriptor,
  locationDescriptor,
  setLocationHref,
  workerLocationConstructorDescriptor,
  workerLocationDescriptor,
};
})();
