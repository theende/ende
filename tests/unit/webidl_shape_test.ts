// Copyright 2026 the Ende authors. MIT license.
import { assertEquals } from "./test_util.ts";

// (Ende only.) Web IDL fixes the shape of an interface's members, and this
// walks every interface on the global object (constructor and prototype) and
// the [LegacyUnforgeable] members of `location`, and lists what differs:
// - an attribute's getter is named "get <name>" and its setter "set <name>";
//   an operation is named after the operation and isn't a constructor;
// - attributes and operations are enumerable; @@iterator and
//   @@asyncIterator are not;
// - a constant is a non-writable, enumerable, non-configurable data property
//   on both the constructor and the prototype;
// - @@iterator is the `entries` function (pair iterables, maplike) or the
//   `values` function (setlike, where `keys` is `values` too), and
//   @@asyncIterator is the `values` function.
//
// The function is sent to workers as source, so it must not use anything
// from outside its own body.
function webidlShapeViolations(): string[] {
  // ECMAScript and V8 builtins: not Web IDL interfaces.
  const builtins = new Set([
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "AsyncDisposableStack",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "DisposableStack",
    "Error",
    "EvalError",
    "FinalizationRegistry",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Function",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Iterator",
    "Map",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "RegExp",
    "Set",
    "SharedArrayBuffer",
    "String",
    "SuppressedError",
    "Symbol",
    "SyntaxError",
    "TypeError",
    "URIError",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
  ]);
  const violations: string[] = [];
  const isConstant = (key: string) => /^[A-Z][A-Z0-9_]*$/.test(key);
  const isConstructor = (f: object) => {
    try {
      // A proxy has [[Construct]] only if its target does.
      new (new Proxy(f as new () => object, { construct: () => ({}) }))();
      return true;
    } catch {
      return false;
    }
  };
  const check = (label: string, object: object, skip: string[]) => {
    for (const key of Reflect.ownKeys(object)) {
      if (skip.includes(key as string)) continue;
      const descriptor = Object.getOwnPropertyDescriptor(object, key)!;
      const { get, set, value, enumerable } = descriptor;
      if (typeof key === "symbol") {
        if (key !== Symbol.iterator && key !== Symbol.asyncIterator) continue;
        const expected = key === Symbol.iterator
          ? ["entries", "values"]
          : ["values"];
        if (!expected.includes(value?.name)) {
          violations.push(
            `${label}[${key.description}] is named ${value?.name}`,
          );
        }
        if (enumerable) {
          violations.push(`${label}[${key.description}] is enumerable`);
        }
        continue;
      }
      if (isConstant(key)) {
        if (
          get || set || descriptor.writable || !enumerable ||
          descriptor.configurable
        ) {
          violations.push(`${label}.${key} is not a constant data property`);
        }
        continue;
      }
      if (get && get.name !== `get ${key}`) {
        violations.push(`${label}.${key} getter is named ${get.name}`);
      }
      if (set && set.name !== `set ${key}`) {
        violations.push(`${label}.${key} setter is named ${set.name}`);
      }
      if (typeof value === "function") {
        // A setlike's `keys` is its `values` function, named "values".
        const alias = (object as Record<string, unknown>)[value.name] === value;
        if (value.name !== key && !alias) {
          violations.push(`${label}.${key} is named ${value.name}`);
        }
        if (isConstructor(value)) {
          violations.push(`${label}.${key} is a constructor`);
        }
      }
      if ((get || set || typeof value === "function") && !enumerable) {
        violations.push(`${label}.${key} is not enumerable`);
      }
    }
  };
  // deno-lint-ignore no-explicit-any
  const checkIterators = (label: string, prototype: any) => {
    if (Object.hasOwn(prototype, Symbol.iterator)) {
      const setlike = Object.hasOwn(prototype, "size") &&
        Object.hasOwn(prototype, "has") && !Object.hasOwn(prototype, "get");
      if (setlike) {
        if (prototype[Symbol.iterator] !== prototype.values) {
          violations.push(`${label}[Symbol.iterator] is not values`);
        }
        if (prototype.keys !== prototype.values) {
          violations.push(`${label}.keys is not values`);
        }
      } else if (prototype[Symbol.iterator] !== prototype.entries) {
        violations.push(`${label}[Symbol.iterator] is not entries`);
      }
    }
    if (
      Object.hasOwn(prototype, Symbol.asyncIterator) &&
      prototype[Symbol.asyncIterator] !== prototype.values
    ) {
      violations.push(`${label}[Symbol.asyncIterator] is not values`);
    }
  };
  for (const name of Object.getOwnPropertyNames(globalThis)) {
    if (builtins.has(name) || !/^[A-Z]/.test(name)) continue;
    let value;
    try {
      // deno-lint-ignore no-explicit-any
      value = (globalThis as any)[name];
    } catch {
      continue;
    }
    if (typeof value !== "function" || typeof value.prototype !== "object") {
      continue;
    }
    check(name, value, ["length", "name", "prototype"]);
    check(`${name}.prototype`, value.prototype, ["constructor"]);
    checkIterators(`${name}.prototype`, value.prototype);
    for (const key of Object.getOwnPropertyNames(value.prototype)) {
      if (isConstant(key) && !Object.hasOwn(value, key)) {
        violations.push(`${name}.${key} is missing`);
      }
    }
    for (const key of Object.getOwnPropertyNames(value)) {
      if (isConstant(key) && !Object.hasOwn(value.prototype, key)) {
        violations.push(`${name}.prototype.${key} is missing`);
      }
    }
  }
  // Without --location, reading `location` throws.
  let location;
  try {
    location = globalThis.location;
  } catch {
    // No location to check.
  }
  if (location) check("location", location, []);
  return violations;
}

Deno.test(function interfaceMembersHaveWebIdlShape() {
  assertEquals(webidlShapeViolations(), []);
});

Deno.test(async function interfaceMembersHaveWebIdlShapeInWorker() {
  const source = `${webidlShapeViolations.toString()}
    postMessage(webidlShapeViolations());`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, []);
  worker.terminate();
});

// What webidlShapeViolations doesn't check, for the interfaces the desktop
// runtime defines: @@toStringTag, the prototype chain, constructors that
// throw, attributes stored as data properties, Window operations that are
// constructors, and IDL constants. Sent to a child as source, so it must not
// use anything from outside its own body.
function desktopWebidlShapeViolations(): string[] {
  // deno-lint-ignore no-explicit-any
  const global = globalThis as any;
  const violations: string[] = [];
  const isConstructor = (f: object) => {
    try {
      new (new Proxy(f as new () => object, { construct: () => ({}) }))();
      return true;
    } catch {
      return false;
    }
  };
  const throwsTypeError = (f: () => unknown) => {
    try {
      f();
      return false;
    } catch (e) {
      return e instanceof TypeError;
    }
  };
  for (
    const name of [
      "UIEvent",
      "FocusEvent",
      "KeyboardEvent",
      "MouseEvent",
      "WheelEvent",
      "Notification",
      "PermissionStatus",
      "Permissions",
      "Clipboard",
    ]
  ) {
    const tag = Object.prototype.toString.call(global[name]?.prototype);
    if (tag !== `[object ${name}]`) {
      violations.push(`${name}.prototype is ${tag}`);
    }
  }
  for (const name of ["PermissionStatus", "Permissions", "Clipboard"]) {
    if (!throwsTypeError(() => new global[name]())) {
      violations.push(`new ${name}() doesn't throw a TypeError`);
    }
  }
  const { Notification } = global;
  if (Object.getPrototypeOf(Notification) !== EventTarget) {
    violations.push("Notification doesn't inherit from EventTarget");
  }
  if (!Object.hasOwn(Notification.prototype, "title")) {
    violations.push("Notification.prototype has no title");
  }
  if (!throwsTypeError(() => Notification("title"))) {
    violations.push("Notification() without new doesn't throw a TypeError");
  }
  const maxActions = Object.getOwnPropertyDescriptor(
    Notification,
    "maxActions",
  );
  if (maxActions?.get?.name !== "get maxActions") {
    violations.push("Notification.maxActions has no getter");
  }
  if (Object.hasOwn(navigator, "permissions")) {
    violations.push("navigator has an own permissions property");
  }
  if (!Object.getOwnPropertyDescriptor(Navigator.prototype, "permissions")) {
    violations.push("Navigator.prototype has no permissions");
  }
  for (
    const event of [
      new global.FocusEvent("focus"),
      new global.KeyboardEvent("keydown"),
      new global.WheelEvent("wheel"),
    ]
  ) {
    const own = Object.getOwnPropertyNames(event);
    if (own.length > 0) {
      violations.push(`${event.constructor.name} has own properties ${own}`);
    }
  }
  for (const name of ["alert", "confirm", "prompt"]) {
    if (isConstructor(global[name])) {
      violations.push(`${name} is a constructor`);
    }
  }
  if (global.KeyboardEvent.DOM_KEY_LOCATION_NUMPAD !== 3) {
    violations.push("KeyboardEvent has no DOM_KEY_LOCATION_ constants");
  }
  if (global.WheelEvent.DOM_DELTA_PAGE !== 2) {
    violations.push("WheelEvent has no DOM_DELTA_ constants");
  }
  return violations;
}

// The desktop runtime defines more interfaces (DESKTOP_JS in
// cli/rt/desktop.rs). This runs that script in a child that isn't a desktop
// app: the ops it reads are in every runtime, but a Dock can only be
// constructed in an app, so a stand-in replaces it.
Deno.test(async function desktopInterfaceMembersHaveWebIdlShape() {
  const desktopRs = new URL("../../cli/rt/desktop.rs", import.meta.url);
  const source = `${webidlShapeViolations.toString()}
    ${desktopWebidlShapeViolations.toString()}
    const rust = Deno.readTextFileSync(new URL(${
    JSON.stringify(desktopRs.href)
  }));
    const desktopJs = rust
      .split('pub const DESKTOP_JS: &str = r#"')[1]
      .split('\\n"#;')[0];
    Deno[Deno.internal].core.ops.Dock = class Dock {};
    (0, eval)(desktopJs);
    console.log(JSON.stringify([
      ...webidlShapeViolations(),
      ...desktopWebidlShapeViolations(),
    ]));`;
  const { success, stdout, stderr } = await new Deno.Command(Deno.execPath(), {
    args: ["eval", source],
  }).output();
  const decoder = new TextDecoder();
  assertEquals(success, true, decoder.decode(stderr));
  assertEquals(JSON.parse(decoder.decode(stdout)), []);
});
