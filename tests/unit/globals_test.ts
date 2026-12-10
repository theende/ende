// Copyright 2018-2026 the Deno authors. MIT license.

import { join } from "@ende/path";
import {
  assert,
  assertEquals,
  assertRejects,
  assertThrows,
} from "./test_util.ts";

Deno.test(function globalThisExists() {
  assert(globalThis != null);
});

Deno.test(function noInternalGlobals() {
  // globalThis.__bootstrap should not be there.
  for (const key of Object.keys(globalThis)) {
    assert(!key.startsWith("_"));
  }
});

Deno.test(function selfExists() {
  assert(self != null);
});

// The descriptor of an attribute of the global object, own or on the first
// prototype that has it: Web IDL puts the WorkerGlobalScope attributes on
// WorkerGlobalScope.prototype.
function globalAttributeDescriptor(name: string): PropertyDescriptor {
  let object = globalThis;
  while (!Object.hasOwn(object, name)) {
    object = Object.getPrototypeOf(object);
  }
  return Object.getOwnPropertyDescriptor(object, name)!;
}

// The Web IDL attribute getter uses the global object for a nullish
// receiver and rejects any other object that isn't the global.
function selfGetterReceivers() {
  const getSelf = globalAttributeDescriptor("self").get!;
  const results: Record<string, string> = {};
  for (
    const [label, receiver] of [
      ["global", globalThis],
      ["null", null],
      ["undefined", undefined],
      ["object", {}],
      ["number", 0],
      ["inherited", Object.create(globalThis)],
    ]
  ) {
    try {
      results[label] = getSelf.call(receiver) === globalThis
        ? "globalThis"
        : "other";
    } catch (error) {
      results[label] = (error as Error).name;
    }
  }
  return results;
}

const expectedSelfGetterReceivers = {
  global: "globalThis",
  null: "globalThis",
  undefined: "globalThis",
  object: "TypeError",
  number: "TypeError",
  inherited: "TypeError",
};

Deno.test(function selfGetterChecksReceiver() {
  assertEquals(selfGetterReceivers(), expectedSelfGetterReceivers);
});

Deno.test(async function selfGetterChecksReceiverInWorker() {
  const source = `${globalAttributeDescriptor.toString()}
    ${selfGetterReceivers.toString()}
    postMessage(selfGetterReceivers());`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, expectedSelfGetterReceivers);
  worker.terminate();
});

// Every attribute getter of the global object checks its receiver like
// `self` does: what it returns for a foreign receiver, by global name.
function globalGetterForeignReceivers(names: string[]) {
  const results: Record<string, string[]> = {};
  for (const name of names) {
    const get = globalAttributeDescriptor(name).get!;
    results[name] = [];
    for (const receiver of [{}, 0, Object.create(globalThis)]) {
      try {
        get.call(receiver);
        results[name].push("returned");
      } catch (error) {
        results[name].push((error as Error).name);
      }
    }
    // A nullish receiver means the global object.
    get.call(undefined);
  }
  return results;
}

function expectedForeignReceivers(names: string[]) {
  return Object.fromEntries(
    names.map((name) => [name, ["TypeError", "TypeError", "TypeError"]]),
  );
}

const windowGetters = [
  "caches",
  "closed",
  "crypto",
  "localStorage",
  "location",
  "name",
  "navigator",
  "performance",
  "sessionStorage",
];

Deno.test(function globalGettersCheckReceiver() {
  assertEquals(
    globalGetterForeignReceivers(windowGetters),
    expectedForeignReceivers(windowGetters),
  );
});

Deno.test(async function globalGettersCheckReceiverInWorker() {
  const workerGetters = [
    "caches",
    "crypto",
    "location",
    "name",
    "navigator",
    "performance",
  ];
  const source = `${globalAttributeDescriptor.toString()}
    ${globalGetterForeignReceivers.toString()}
    postMessage(globalGetterForeignReceivers(${
    JSON.stringify(workerGetters)
  }));`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, expectedForeignReceivers(workerGetters));
  worker.terminate();
});

// (Ende only.) The attributes of the global object have the accessors Web
// IDL gives them: a getter named "get <name>", and a setter named
// "set <name>" unless the attribute is readonly without [Replaceable] or
// [PutForwards]. For each name: [getter name, setter name].
function globalAttributeAccessorNames(names: string[]) {
  return Object.fromEntries(names.map((name) => {
    const desc = globalAttributeDescriptor(name);
    return [name, [desc.get?.name, desc.set?.name ?? null]];
  }));
}

Deno.test(function globalAttributeAccessorsAreNamed() {
  assertEquals(
    globalAttributeAccessorNames([
      "caches",
      "closed",
      "crypto",
      "location",
      "name",
      "navigator",
      "onload",
      "performance",
      "self",
    ]),
    {
      caches: ["get caches", null],
      closed: ["get closed", null],
      crypto: ["get crypto", null],
      location: ["get location", "set location"],
      name: ["get name", "set name"],
      navigator: ["get navigator", null],
      onload: ["get onload", "set onload"],
      performance: ["get performance", "set performance"],
      self: ["get self", "set self"],
    },
  );
  // localStorage and sessionStorage are readonly too, so `localStorage = x`
  // throws a TypeError in strict code (webstorage_test.ts).
  assertEquals(
    globalAttributeDescriptor("localStorage").get?.name,
    "get localStorage",
  );
  assertEquals(
    globalAttributeDescriptor("sessionStorage").get?.name,
    "get sessionStorage",
  );
});

Deno.test(async function globalAttributeAccessorsAreNamedInWorker() {
  const source = `${globalAttributeDescriptor.toString()}
    ${globalAttributeAccessorNames.toString()}
    postMessage(globalAttributeAccessorNames(${
    JSON.stringify([
      "caches",
      "crypto",
      "location",
      "name",
      "navigator",
      "onmessage",
      "performance",
      "self",
    ])
  }));`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, {
    caches: ["get caches", null],
    crypto: ["get crypto", null],
    location: ["get location", null],
    name: ["get name", "set name"],
    navigator: ["get navigator", null],
    onmessage: ["get onmessage", "set onmessage"],
    performance: ["get performance", "set performance"],
    self: ["get self", null],
  });
  worker.terminate();
});

// (Ende only.) Assigning to a readonly attribute of the global object throws
// in strict mode, as there is no setter.
Deno.test(function readonlyGlobalAttributesRejectAssignment() {
  for (const name of ["caches", "closed", "crypto", "navigator"]) {
    // deno-lint-ignore no-explicit-any
    const before = (globalThis as any)[name];
    assertThrows(() => {
      // deno-lint-ignore no-explicit-any
      (globalThis as any)[name] = 1;
    }, TypeError);
    // deno-lint-ignore no-explicit-any
    assert((globalThis as any)[name] === before, name);
  }
});

// (Ende only.) Assigning to a [Replaceable] attribute of the global object
// replaces it with an own data property holding the value.
Deno.test(function replaceableGlobalAttributesAreReplaced() {
  for (const name of ["performance", "self"]) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name)!;
    try {
      // deno-lint-ignore no-explicit-any
      (globalThis as any)[name] = 1;
      assertEquals(Object.getOwnPropertyDescriptor(globalThis, name), {
        value: 1,
        writable: true,
        enumerable: true,
        configurable: true,
      });
    } finally {
      Object.defineProperty(globalThis, name, original);
    }
  }
  assertThrows(
    () => globalAttributeDescriptor("performance").set!.call({}, 1),
    TypeError,
  );
});

// (Ende only.) `location` is [PutForwards=href]: assigning to it assigns to
// `location.href`, which Ende doesn't support.
Deno.test(function locationAssignmentForwardsToHref() {
  const desc = Object.getOwnPropertyDescriptor(globalThis, "location")!;
  assertEquals(desc.configurable, false);
  assertThrows(
    () => {
      // deno-lint-ignore no-global-assign
      location = "https://example.com/" as unknown as Location;
    },
    DOMException,
    'Cannot set "location.href"',
  );
  assertThrows(() => desc.set!.call({}, "https://example.com/"), TypeError);
});

// (Ende only.) In a worker, the attributes of WorkerGlobalScope and of the
// WindowOrWorkerGlobalScope mixin are on WorkerGlobalScope.prototype, not on
// the global object: only DedicatedWorkerGlobalScope is [Global]. A readonly
// one rejects assignment; a [Replaceable] one is replaced by an own property.
function workerGlobalScopeAttributes() {
  const names = [
    "caches",
    "crypto",
    "location",
    "navigator",
    "performance",
    "self",
  ];
  // deno-lint-ignore no-explicit-any
  const proto = (globalThis as any).WorkerGlobalScope.prototype;
  const placement = names.map((name) => [
    name,
    Object.hasOwn(globalThis, name),
    Object.hasOwn(proto, name),
  ]);
  let assignSelf = "returned";
  try {
    // deno-lint-ignore no-explicit-any
    (globalThis as any).self = 1;
  } catch (error) {
    assignSelf = (error as Error).name;
  }
  // deno-lint-ignore no-explicit-any
  (globalThis as any).performance = 1;
  const performance = Object.getOwnPropertyDescriptor(
    globalThis,
    "performance",
  );
  return { placement, assignSelf, performance };
}

Deno.test(async function workerGlobalScopeAttributesOnPrototype() {
  const source = `${workerGlobalScopeAttributes.toString()}
    postMessage(workerGlobalScopeAttributes());`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, {
    placement: [
      ["caches", false, true],
      ["crypto", false, true],
      ["location", false, true],
      ["navigator", false, true],
      ["performance", false, true],
      ["self", false, true],
    ],
    assignSelf: "TypeError",
    performance: {
      value: 1,
      writable: true,
      enumerable: true,
      configurable: true,
    },
  });
  worker.terminate();
});

// The event handler attributes of the global object (`onerror`, `onload`,
// ...) check their receiver like its other attributes do. For each one: what
// its getter and setter do with foreign receivers, and whether a nullish
// receiver means the global object.
function globalEventHandlerReceivers() {
  const results: Record<string, string[]> = {};
  for (const name of Object.getOwnPropertyNames(globalThis)) {
    const desc = Object.getOwnPropertyDescriptor(globalThis, name)!;
    if (!name.startsWith("on") || !desc.get || !desc.set) continue;
    results[name] = [];
    for (const receiver of [{}, 0, Object.create(globalThis)]) {
      for (
        const call of [
          () => desc.get!.call(receiver),
          () => desc.set!.call(receiver, null),
        ]
      ) {
        try {
          call();
          results[name].push("returned");
        } catch (error) {
          results[name].push((error as Error).name);
        }
      }
    }
    const handler = () => {};
    desc.set.call(undefined, handler);
    // deno-lint-ignore no-explicit-any
    const viaGlobal = (globalThis as any)[name] === handler;
    const viaNull = desc.get.call(null) === handler;
    desc.set.call(null, null);
    results[name].push(`nullish: ${viaGlobal && viaNull}`);
  }
  return results;
}

function expectedEventHandlerReceivers(names: string[]) {
  return Object.fromEntries(
    names.map((name) => [name, [
      ...Array(6).fill("TypeError"),
      "nullish: true",
    ]]),
  );
}

Deno.test(function globalEventHandlersCheckReceiver() {
  assertEquals(
    globalEventHandlerReceivers(),
    expectedEventHandlerReceivers([
      "onbeforeunload",
      "onerror",
      "onload",
      "onunhandledrejection",
      "onunload",
    ]),
  );
});

Deno.test(async function globalEventHandlersCheckReceiverInWorker() {
  const source = `${globalEventHandlerReceivers.toString()}
    postMessage(globalEventHandlerReceivers());`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(
    await promise,
    expectedEventHandlerReceivers([
      "onerror",
      "onmessage",
      "onunhandledrejection",
    ]),
  );
  worker.terminate();
});

// https://webidl.spec.whatwg.org/#interface-prototype-object
function toStringTagDescriptors(names: string[]) {
  return names.map((name) => [
    name,
    Object.getOwnPropertyDescriptor(
      // deno-lint-ignore no-explicit-any
      (globalThis as any)[name].prototype,
      Symbol.toStringTag,
    ),
  ]);
}

function expectedToStringTagDescriptors(names: string[]) {
  return names.map((name) => [
    name,
    { value: name, writable: false, enumerable: false, configurable: true },
  ]);
}

Deno.test(function interfacePrototypesHaveToStringTag() {
  const names = [
    "ImageBitmap",
    "ImageBitmapRenderingContext",
    "NavigatorUAData",
    "OffscreenCanvas",
    "Storage",
  ];
  assertEquals(
    toStringTagDescriptors(names),
    expectedToStringTagDescriptors(names),
  );
  assertEquals(
    Object.prototype.toString.call(localStorage),
    "[object Storage]",
  );
});

Deno.test(async function workerInterfacePrototypesHaveToStringTag() {
  const names = ["NavigatorUAData", "WorkerNavigator"];
  const source = `${toStringTagDescriptors.toString()}
    postMessage([
      toStringTagDescriptors(${JSON.stringify(names)}),
      Object.prototype.toString.call(navigator),
    ]);`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, [
    expectedToStringTagDescriptors(names),
    "[object WorkerNavigator]",
  ]);
  worker.terminate();
});

// The global scope interfaces get a data property too, not an accessor.
Deno.test(function windowPrototypeHasToStringTag() {
  assertEquals(
    toStringTagDescriptors(["Window"]),
    expectedToStringTagDescriptors(["Window"]),
  );
  assertEquals(Object.prototype.toString.call(globalThis), "[object Window]");
});

Deno.test(async function workerGlobalScopePrototypesHaveToStringTag() {
  const names = ["WorkerGlobalScope", "DedicatedWorkerGlobalScope"];
  // Through JSON: an accessor descriptor's getter can't be posted.
  const source = `${toStringTagDescriptors.toString()}
    postMessage(JSON.parse(JSON.stringify([
      toStringTagDescriptors(${JSON.stringify(names)}),
      Object.prototype.toString.call(globalThis),
    ])));`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  assertEquals(await promise, [
    expectedToStringTagDescriptors(names),
    "[object DedicatedWorkerGlobalScope]",
  ]);
  worker.terminate();
});

Deno.test(function globalThisWindowEqualsUndefined() {
  assert(globalThis.window === undefined);
});

Deno.test(function globalThisEqualsSelf() {
  assert(globalThis === self);
});

Deno.test(function globalThisConstructorLength() {
  assert(globalThis.constructor.length === 0);
});

Deno.test(function globalThisInstanceofEventTarget() {
  assert(globalThis instanceof EventTarget);
});

Deno.test(function navigatorInstanceofNavigator() {
  // TODO(nayeemrmn): Add `Navigator` to deno_lint globals.
  // deno-lint-ignore no-undef
  assert(navigator instanceof Navigator);
});

Deno.test(function DenoNamespaceExists() {
  assert(Deno != null);
});

Deno.test(function DenoNamespaceIsNotFrozen() {
  assert(!Object.isFrozen(Deno));
});

Deno.test(function DenoNamespaceLazyPropertiesAreWritable() {
  const deno = Deno as unknown as Record<string, unknown>;
  const lazyProperties = [
    "serve",
    "serveHttp",
    "upgradeWebSocket",
    "Command",
  ];

  for (const name of lazyProperties) {
    const descriptor = Object.getOwnPropertyDescriptor(Deno, name);
    assert(descriptor);
    try {
      const original = deno[name];
      assert(typeof original === "function");
      const replacement = new Proxy(original, {});

      deno[name] = replacement;

      assertEquals(deno[name], replacement);
      const replacementDescriptor = Object.getOwnPropertyDescriptor(Deno, name);
      assert(replacementDescriptor);
      assertEquals(replacementDescriptor.value, replacement);
      assert(replacementDescriptor.writable);
      assert(replacementDescriptor.enumerable);
      assert(replacementDescriptor.configurable);
    } finally {
      Object.defineProperty(Deno, name, descriptor);
    }
  }
});

Deno.test(function webAssemblyExists() {
  assert(typeof WebAssembly.compile === "function");
});

// @ts-ignore This is not publicly typed namespace, but it's there for sure.
const core = Deno[Deno.internal].core;

Deno.test(function DenoNamespaceConfigurable() {
  const desc = Object.getOwnPropertyDescriptor(globalThis, "Deno");
  assert(desc);
  assert(desc.configurable);
  assert(!desc.writable);
});

Deno.test(function DenoCoreNamespaceIsImmutable() {
  const { print } = core;
  try {
    core.print = 1;
  } catch {
    // pass
  }
  assert(print === core.print);
  try {
    delete core.print;
  } catch {
    // pass
  }
  assert(print === core.print);
});

Deno.test(async function windowQueueMicrotask() {
  let resolve1: () => void | undefined;
  let resolve2: () => void | undefined;
  let microtaskDone = false;
  const p1 = new Promise<void>((res) => {
    resolve1 = () => {
      microtaskDone = true;
      res();
    };
  });
  const p2 = new Promise<void>((res) => {
    resolve2 = () => {
      assert(microtaskDone);
      res();
    };
  });
  globalThis.queueMicrotask(resolve1!);
  setTimeout(resolve2!, 0);
  await p1;
  await p2;
});

Deno.test(function webApiGlobalThis() {
  assert(globalThis.FormData !== null);
  assert(globalThis.TextEncoder !== null);
  assert(globalThis.TextEncoderStream !== null);
  assert(globalThis.TextDecoder !== null);
  assert(globalThis.TextDecoderStream !== null);
  assert(globalThis.CountQueuingStrategy !== null);
  assert(globalThis.ByteLengthQueuingStrategy !== null);
});

Deno.test(function windowNameIsDefined() {
  assertEquals(typeof globalThis.name, "string");
  assertEquals(name, "");
  name = "foobar";
  assertEquals(name, "foobar");
  name = "";
  assertEquals(name, "");
});

// (Ende only.) Window's `name` is a Web IDL attribute of the global object: an
// accessor pair that converts the assigned value to a DOMString.
Deno.test(function windowNameIsDOMStringAttribute() {
  const desc = Object.getOwnPropertyDescriptor(globalThis, "name")!;
  assertEquals(
    [desc.get?.name, desc.set?.name, desc.enumerable, desc.configurable],
    ["get name", "set name", true, true],
  );
  try {
    name = 1 as unknown as string;
    assertEquals(name, "1");
    name = { toString: () => "object" } as unknown as string;
    assertEquals(name, "object");
    assertThrows(() => {
      name = Symbol() as unknown as string;
    }, TypeError);
    assertEquals(name, "object");
    desc.set!.call(undefined, null);
    assertEquals(name, "null");
    assertThrows(() => Reflect.apply(desc.set!, globalThis, []), TypeError);
    assertThrows(() => desc.set!.call({}, "foreign"), TypeError);
    assertEquals(name, "null");
  } finally {
    name = "";
  }
});

// (Ende only.) In a worker, `name` is a [Replaceable] readonly attribute of
// DedicatedWorkerGlobalScope. That interface is [Global], so the attribute is
// on the global object itself, not on a prototype. It returns the `name`
// option of the Worker, and assigning to it replaces it with an own data
// property.
function dedicatedWorkerName() {
  // deno-lint-ignore no-explicit-any
  const global = globalThis as any;
  const desc = Object.getOwnPropertyDescriptor(globalThis, "name")!;
  const before = {
    onPrototypes: [
      global.DedicatedWorkerGlobalScope.prototype,
      global.WorkerGlobalScope.prototype,
    ].some((proto) => Object.hasOwn(proto, "name")),
    accessors: [
      desc.get?.name,
      desc.set?.name,
      desc.enumerable,
      desc.configurable,
    ],
    name: global.name,
  };
  global.name = 1;
  return { before, after: Object.getOwnPropertyDescriptor(globalThis, "name") };
}

async function runDedicatedWorkerName(options: WorkerOptions) {
  const source = `${dedicatedWorkerName.toString()}
    postMessage(dedicatedWorkerName());`;
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module", ...options },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  const result = await promise;
  worker.terminate();
  return result;
}

function expectedDedicatedWorkerName(name: string) {
  return {
    before: {
      onPrototypes: false,
      accessors: ["get name", "set name", true, true],
      name,
    },
    after: { value: 1, writable: true, enumerable: true, configurable: true },
  };
}

Deno.test(async function dedicatedWorkerNameIsReplaceableAttribute() {
  assertEquals(
    await runDedicatedWorkerName({ name: "named worker" }),
    expectedDedicatedWorkerName("named worker"),
  );
  assertEquals(
    await runDedicatedWorkerName({}),
    expectedDedicatedWorkerName(""),
  );
});

Deno.test(async function promiseWithResolvers() {
  {
    const { promise, resolve } = Promise.withResolvers();
    resolve(true);
    assert(await promise);
  }
  {
    const { promise, reject } = Promise.withResolvers();
    reject(new Error("boom!"));
    await assertRejects(() => promise, Error, "boom!");
  }
});

Deno.test(async function arrayFromAsync() {
  // Taken from https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Array/fromAsync#examples
  // Thank you.
  const asyncIterable = (async function* () {
  for (let i = 0; i < 5; i++) {
    await new Promise((resolve) => setTimeout(resolve, 10 * i));
    yield i;
  }
  })();

  const a = await Array.fromAsync(asyncIterable);
  assertEquals(a, [0, 1, 2, 3, 4]);

  const b = await Array.fromAsync(new Map([[1, 2], [3, 4]]));
  assertEquals(b, [[1, 2], [3, 4]]);
});

// Taken from https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Object/groupBy#examples
Deno.test(function objectGroupBy() {
  const inventory = [
    { name: "asparagus", type: "vegetables", quantity: 5 },
    { name: "bananas", type: "fruit", quantity: 0 },
    { name: "goat", type: "meat", quantity: 23 },
    { name: "cherries", type: "fruit", quantity: 5 },
    { name: "fish", type: "meat", quantity: 22 },
  ];
  const result = Object.groupBy(inventory, ({ type }) => type);
  assertEquals(result, {
    vegetables: [
      { name: "asparagus", type: "vegetables", quantity: 5 },
    ],
    fruit: [
      { name: "bananas", type: "fruit", quantity: 0 },
      { name: "cherries", type: "fruit", quantity: 5 },
    ],
    meat: [
      { name: "goat", type: "meat", quantity: 23 },
      { name: "fish", type: "meat", quantity: 22 },
    ],
  });
});

Deno.test(function objectGroupByEmpty() {
  const empty: string[] = [];
  const result = Object.groupBy(empty, () => "abc");
  assertEquals(result.abc, undefined);
});

// Taken from https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Map/groupBy#examples
Deno.test(function mapGroupBy() {
  const inventory = [
    { name: "asparagus", type: "vegetables", quantity: 9 },
    { name: "bananas", type: "fruit", quantity: 5 },
    { name: "goat", type: "meat", quantity: 23 },
    { name: "cherries", type: "fruit", quantity: 12 },
    { name: "fish", type: "meat", quantity: 22 },
  ];
  const restock = { restock: true };
  const sufficient = { restock: false };
  const result = Map.groupBy(
    inventory,
    ({ quantity }) => quantity < 6 ? restock : sufficient,
  );
  assertEquals(result.get(restock), [{
    name: "bananas",
    type: "fruit",
    quantity: 5,
  }]);
});

// Regression test for https://github.com/denoland/deno/issues/30012
Deno.test(function globalGlobalIsWritable() {
  // @ts-ignore the typings here are wrong
  globalThis.global = "can write to `global`";
  // @ts-ignore the typings here are wrong
  globalThis.global = globalThis;
});

Deno.test(async function overwriteEventOnExternalModuleShouldNotCrash() {
  const tmpDir = await Deno.makeTempDir();

  const externalModulePath = join(tmpDir, "overwrite_event.ts");
  const externalModuleContent =
    `globalThis.Event = class {}; export default {};`;
  await Deno.writeTextFile(externalModulePath, externalModuleContent);

  const entrypointPath = join(tmpDir, "index.ts");
  const entrypointContent = `import("./overwrite_event.ts");`;
  await Deno.writeTextFile(entrypointPath, entrypointContent);

  const command = new Deno.Command(Deno.execPath(), {
    args: ["run", "-A", entrypointPath],
    stdout: "null",
    stderr: "null",
  });
  const child = command.spawn();

  const status = await child.status;
  assert(status.success);
  await Deno.remove(tmpDir, { recursive: true });
});

Deno.test(function navigatorPlatformExists() {
  switch (Deno.build.os) {
    case "linux": {
      assertEquals(navigator.platform, `Linux ${Deno.build.arch}`);
      break;
    }
    case "darwin": {
      assertEquals(navigator.platform, "MacIntel");
      break;
    }
    case "windows": {
      assertEquals(navigator.platform, "Win32");
      break;
    }
  }
});
