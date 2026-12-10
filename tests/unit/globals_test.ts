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
  "crossOriginIsolated",
  "crypto",
  "isSecureContext",
  "localStorage",
  "location",
  "name",
  "navigator",
  "origin",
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
    "crossOriginIsolated",
    "crypto",
    "isSecureContext",
    "location",
    "name",
    "navigator",
    "origin",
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
      "crossOriginIsolated",
      "crypto",
      "isSecureContext",
      "location",
      "name",
      "navigator",
      "onload",
      "origin",
      "performance",
      "self",
    ]),
    {
      caches: ["get caches", null],
      closed: ["get closed", null],
      crossOriginIsolated: ["get crossOriginIsolated", null],
      crypto: ["get crypto", null],
      isSecureContext: ["get isSecureContext", null],
      location: ["get location", "set location"],
      name: ["get name", "set name"],
      navigator: ["get navigator", null],
      onload: ["get onload", "set onload"],
      origin: ["get origin", "set origin"],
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
      "crossOriginIsolated",
      "crypto",
      "isSecureContext",
      "location",
      "name",
      "navigator",
      "onmessage",
      "origin",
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
    crossOriginIsolated: ["get crossOriginIsolated", null],
    crypto: ["get crypto", null],
    isSecureContext: ["get isSecureContext", null],
    location: ["get location", null],
    name: ["get name", "set name"],
    navigator: ["get navigator", null],
    onmessage: ["get onmessage", "set onmessage"],
    origin: ["get origin", "set origin"],
    performance: ["get performance", "set performance"],
    self: ["get self", null],
  });
  worker.terminate();
});

// (Ende only.) Assigning to a readonly attribute of the global object throws
// in strict mode, as there is no setter.
Deno.test(function readonlyGlobalAttributesRejectAssignment() {
  for (
    const name of [
      "caches",
      "closed",
      "crossOriginIsolated",
      "crypto",
      "isSecureContext",
      "navigator",
    ]
  ) {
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
  for (const name of ["origin", "performance", "self"]) {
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
    "crossOriginIsolated",
    "crypto",
    "isSecureContext",
    "location",
    "navigator",
    "origin",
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
      ["crossOriginIsolated", false, true],
      ["crypto", false, true],
      ["isSecureContext", false, true],
      ["location", false, true],
      ["navigator", false, true],
      ["origin", false, true],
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
// ...), own or on its prototypes below EventTarget.prototype, check their
// receiver like its other attributes do. For each one: what its getter and
// setter do with foreign receivers, and whether a nullish receiver means the
// global object.
function globalEventHandlerReceivers() {
  const results: Record<string, string[]> = {};
  const names: string[] = [];
  for (
    let object = globalThis;
    object !== EventTarget.prototype;
    object = Object.getPrototypeOf(object)
  ) {
    names.push(...Object.getOwnPropertyNames(object));
  }
  for (const name of names.sort()) {
    const desc = globalAttributeDescriptor(name);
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
      "onrejectionhandled",
      "onunhandledrejection",
      "onunload",
    ]),
  );
});

Deno.test(async function globalEventHandlersCheckReceiverInWorker() {
  const source = `${globalAttributeDescriptor.toString()}
    ${globalEventHandlerReceivers.toString()}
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
      "onlanguagechange",
      "onmessage",
      "onmessageerror",
      "onoffline",
      "ononline",
      "onrejectionhandled",
      "onunhandledrejection",
    ]),
  );
  worker.terminate();
});

// Runs `source` in a module worker, posts `message` to it, and resolves with
// the first message the worker posts back.
async function messageFromWorker(
  source: string,
  message?: unknown,
): Promise<unknown> {
  const worker = new Worker(
    `data:application/javascript,${encodeURIComponent(source)}`,
    { type: "module" },
  );
  const { promise, resolve } = Promise.withResolvers<unknown>();
  worker.onmessage = (e) => resolve(e.data);
  if (message !== undefined) worker.postMessage(message);
  try {
    return await promise;
  } finally {
    worker.terminate();
  }
}

// Where a member of a worker's global object is, and its shape: the holder,
// then the getter and setter names of an attribute, or the type, length,
// writable, enumerable and configurable of an operation.
function workerGlobalMembers(names: string[]) {
  // deno-lint-ignore no-explicit-any
  const proto = (globalThis as any).WorkerGlobalScope.prototype;
  return Object.fromEntries(names.map((name) => {
    const holder = Object.hasOwn(globalThis, name)
      ? "global"
      : Object.hasOwn(proto, name)
      ? "WorkerGlobalScope.prototype"
      : "missing";
    const desc = Object.getOwnPropertyDescriptor(
      holder === "global" ? globalThis : proto,
      name,
    );
    if (desc === undefined) return [name, [holder]];
    if (desc.get) {
      return [name, [holder, desc.get.name, desc.set?.name ?? null]];
    }
    return [name, [
      holder,
      typeof desc.value,
      desc.value.length,
      desc.writable,
      desc.enumerable,
      desc.configurable,
    ]];
  }));
}

// (Ende only.) In a worker, the operations and event handlers of
// WorkerGlobalScope and of the WindowOrWorkerGlobalScope mixin are on
// WorkerGlobalScope.prototype as Web IDL says. Those of
// DedicatedWorkerGlobalScope, which is [Global], stay on the global object.
Deno.test(async function workerGlobalScopeMembersOnPrototype() {
  const operations = {
    atob: 1,
    btoa: 1,
    clearInterval: 0,
    clearTimeout: 0,
    createImageBitmap: 1,
    fetch: 1,
    queueMicrotask: 1,
    reportError: 1,
    setInterval: 1,
    setTimeout: 1,
    structuredClone: 1,
  };
  const handlers = [
    "onerror",
    "onlanguagechange",
    "onoffline",
    "ononline",
    "onrejectionhandled",
    "onunhandledrejection",
  ];
  const names = [
    ...Object.keys(operations),
    ...handlers,
    "close",
    "onmessage",
    "onmessageerror",
    "postMessage",
  ];
  const source = `${workerGlobalMembers.toString()}
    postMessage(workerGlobalMembers(${JSON.stringify(names)}));`;
  assertEquals(await messageFromWorker(source), {
    ...Object.fromEntries(
      Object.entries(operations).map(([name, length]) => [
        name,
        ["WorkerGlobalScope.prototype", "function", length, true, true, true],
      ]),
    ),
    ...Object.fromEntries(handlers.map((name) => [
      name,
      ["WorkerGlobalScope.prototype", `get ${name}`, `set ${name}`],
    ])),
    close: ["global", "function", 0, true, true, true],
    onmessage: ["global", "get onmessage", "set onmessage"],
    onmessageerror: ["global", "get onmessageerror", "set onmessageerror"],
    postMessage: ["global", "function", 1, true, true, true],
  });
});

// What the operations of a worker's global object do when called on a
// receiver that isn't the global object: Web IDL throws a TypeError, or
// rejects with one for an operation that returns a promise.
async function workerOperationForeignReceivers() {
  addEventListener("error", (e) => e.preventDefault());
  const calls: [string, unknown[]][] = [
    ["atob", ["YQ=="]],
    ["btoa", ["a"]],
    ["clearInterval", [0]],
    ["clearTimeout", [0]],
    ["createImageBitmap", [new ImageData(1, 1)]],
    ["fetch", ["data:,x"]],
    ["postMessage", ["posted with a foreign receiver"]],
    ["queueMicrotask", [() => {}]],
    ["reportError", [new Error("reported with a foreign receiver")]],
    ["setInterval", [() => {}, 1e6]],
    ["setTimeout", [() => {}, 1e6]],
    ["structuredClone", [1]],
    // Last: it would close the worker.
    ["close", []],
  ];
  const results: Record<string, string> = {};
  for (const [name, args] of calls) {
    // deno-lint-ignore no-explicit-any
    const operation = (globalThis as any)[name];
    try {
      const value = operation.apply({}, args);
      results[name] = value instanceof Promise
        ? await value.then(
          () => "fulfilled",
          (error) => `rejected ${error.name}`,
        )
        : "returned";
    } catch (error) {
      results[name] = (error as Error).name;
    }
  }
  return results;
}

Deno.test(async function workerOperationsCheckReceiver() {
  const source = `${workerOperationForeignReceivers.toString()}
    postMessage(await workerOperationForeignReceivers());`;
  assertEquals(await messageFromWorker(source), {
    atob: "TypeError",
    btoa: "TypeError",
    clearInterval: "TypeError",
    clearTimeout: "TypeError",
    createImageBitmap: "rejected TypeError",
    fetch: "rejected TypeError",
    postMessage: "TypeError",
    queueMicrotask: "TypeError",
    reportError: "TypeError",
    setInterval: "TypeError",
    setTimeout: "TypeError",
    structuredClone: "TypeError",
    close: "TypeError",
  });
});

// The operations still work when called unqualified, or on `self`: both
// find them on WorkerGlobalScope.prototype through the global object.
async function workerOperationsUnqualified() {
  const results: Record<string, unknown> = {};
  results.atob = atob("YQ==");
  results.btoa = btoa("a");
  results.structuredClone = structuredClone({ a: 1 });
  results.queueMicrotask = await new Promise((resolve) =>
    queueMicrotask(() => resolve("ran"))
  );
  const cleared = setTimeout(() => results.clearTimeout = "fired", 0);
  clearTimeout(cleared);
  results.setTimeout = await new Promise((resolve) =>
    setTimeout((value: string) => resolve(value), 0, "fired")
  );
  results.setInterval = await new Promise((resolve) => {
    const id = setInterval(() => {
      clearInterval(id);
      resolve("fired");
    }, 0);
  });
  results.clearTimeout ??= "cleared";
  results.selfSetTimeout = await new Promise((resolve) =>
    self.setTimeout(() => resolve("fired"), 0)
  );
  results.fetch = await (await fetch("data:,fetched")).text();
  results.reportError = await new Promise((resolve) => {
    addEventListener("error", (e) => {
      e.preventDefault();
      resolve(e.error.message);
    }, { once: true });
    reportError(new Error("reported"));
  });
  results.createImageBitmap = (await createImageBitmap(new ImageData(1, 1)))
    .width;
  return results;
}

Deno.test(async function workerOperationsWorkUnqualified() {
  const source = `${workerOperationsUnqualified.toString()}
    postMessage(await workerOperationsUnqualified());`;
  assertEquals(await messageFromWorker(source), {
    atob: "a",
    btoa: "YQ==",
    structuredClone: { a: 1 },
    queueMicrotask: "ran",
    setTimeout: "fired",
    setInterval: "fired",
    clearTimeout: "cleared",
    selfSetTimeout: "fired",
    fetch: "fetched",
    reportError: "reported",
    createImageBitmap: 1,
  });
});

// The event handlers of a worker's global object work when assigned
// unqualified (strict mode: a module worker) or on `self`, next to listeners
// added with addEventListener, and stop when set to null.
async function workerEventHandlers() {
  const log: string[] = [];
  const tick = () => new Promise((resolve) => setTimeout(resolve, 10));
  // The global object's `onerror` gets the error's fields as arguments, and
  // returning true cancels the event.
  onerror = ((...args: [string, string, number, number, Error]) => {
    log.push(`onerror: ${args[4].message}`);
    return true;
  }) as unknown as typeof onerror;
  addEventListener("error", () => log.push("error listener"));
  setTimeout(() => {
    throw new Error("thrown");
  });
  await tick();
  onerror = null;
  log.push(`onerror after null: ${onerror}`);
  self.onunhandledrejection = (e) => {
    log.push(`onunhandledrejection: ${e.reason}`);
    e.preventDefault();
  };
  onrejectionhandled = (e) => log.push(`onrejectionhandled: ${e.reason}`);
  const rejected = Promise.reject("late");
  await tick();
  rejected.catch(() => {});
  await tick();
  // deno-lint-ignore no-explicit-any
  (globalThis as any).onmessageerror = (e: MessageEvent) =>
    log.push(`onmessageerror: ${e.type}`);
  dispatchEvent(new MessageEvent("messageerror"));
  return log;
}

Deno.test(async function workerEventHandlersWork() {
  const source = `${workerEventHandlers.toString()}
    onmessage = async () => postMessage(await workerEventHandlers());`;
  assertEquals(await messageFromWorker(source, "start"), [
    "onerror: thrown",
    "error listener",
    "onerror after null: null",
    "onunhandledrejection: late",
    "onrejectionhandled: late",
    "onmessageerror: messageerror",
  ]);
});

// The operations of Window and of the WindowOrWorkerGlobalScope mixin, own
// properties of the global object as Window is [Global], with the length Web
// IDL gives each.
const windowOperations = {
  alert: 0,
  atob: 1,
  btoa: 1,
  clearInterval: 0,
  clearTimeout: 0,
  close: 0,
  confirm: 0,
  createImageBitmap: 1,
  fetch: 1,
  prompt: 0,
  queueMicrotask: 1,
  reportError: 1,
  setInterval: 1,
  setTimeout: 1,
  structuredClone: 1,
};

// (Ende only.) Each is a data property holding a function named like it,
// also when its implementation loads lazily, which isn't a constructor.
Deno.test(function windowOperationsHaveWebIdlShape() {
  // The first call finds V8's own queueMicrotask, which mustn't change the
  // property's attributes.
  queueMicrotask(() => {});
  const shapes = Object.fromEntries(
    Object.keys(windowOperations).map((name) => {
      const desc = Object.getOwnPropertyDescriptor(globalThis, name)!;
      return [name, [
        typeof desc.value,
        desc.value?.name,
        desc.value?.length,
        Object.hasOwn(desc.value ?? {}, "prototype"),
        desc.writable,
        desc.enumerable,
        desc.configurable,
      ]];
    }),
  );
  assertEquals(
    shapes,
    Object.fromEntries(
      Object.entries(windowOperations).map(([name, length]) => [
        name,
        ["function", name, length, false, true, true, true],
      ]),
    ),
  );
});

// (Ende only.) Like in a worker, the operations reject a receiver that isn't
// the global object: a TypeError, or a promise rejected with one.
Deno.test(async function windowOperationsCheckReceiver() {
  addEventListener("error", (e) => e.preventDefault(), { once: true });
  const calls: [string, unknown[]][] = [
    ["alert", ["foreign receiver"]],
    ["atob", ["YQ=="]],
    ["btoa", ["a"]],
    ["clearInterval", [0]],
    ["clearTimeout", [0]],
    ["confirm", ["foreign receiver"]],
    ["createImageBitmap", [new ImageData(1, 1)]],
    ["fetch", ["data:,x"]],
    ["prompt", ["foreign receiver"]],
    ["queueMicrotask", [() => {}]],
    ["reportError", [new Error("reported with a foreign receiver")]],
    ["setInterval", [() => {}, 1e6]],
    ["setTimeout", [() => {}, 1e6]],
    ["structuredClone", [1]],
  ];
  const results: Record<string, string> = {};
  for (const [name, args] of calls) {
    // deno-lint-ignore no-explicit-any
    const operation = (globalThis as any)[name];
    try {
      const value = operation.apply({}, args);
      results[name] = value instanceof Promise
        ? await value.then(
          () => "fulfilled",
          (error) => `rejected ${error.name}`,
        )
        : "returned";
    } catch (error) {
      results[name] = (error as Error).name;
    }
  }
  assertEquals(
    results,
    Object.fromEntries(
      calls.map(([name]) => [
        name,
        name === "createImageBitmap" || name === "fetch"
          ? "rejected TypeError"
          : "TypeError",
      ]),
    ),
  );
});

// `close` would end the test process, so it runs in a child.
Deno.test(async function windowCloseChecksReceiver() {
  const { stdout } = await new Deno.Command(Deno.execPath(), {
    args: [
      "eval",
      "try { close.call({}); console.log('returned'); } catch (e) { console.log(e.name); }",
    ],
    stderr: "inherit",
  }).output();
  assertEquals(new TextDecoder().decode(stdout).trim(), "TypeError");
});

// (Ende only.) A proxy isn't a platform object, so the EventTarget operations
// reject it, also as a stand-in for the global object.
Deno.test(function eventTargetOperationsRejectProxy() {
  const listener = () => {};
  for (const target of [globalThis, new EventTarget()]) {
    const proxy = new Proxy(target, {});
    assertThrows(() => proxy.addEventListener("foo", listener), TypeError);
    assertThrows(() => proxy.removeEventListener("foo", listener), TypeError);
    assertThrows(() => proxy.dispatchEvent(new Event("foo")), TypeError);
  }
});

// (Ende only.) The global object is an immutable prototype exotic object, as
// Web IDL makes the global object of a [Global] interface: its prototype can
// only be "set" to the one it has. For the given interface names, from the
// global object's own one up to EventTarget, this returns what checks the
// prototype chain and the interface objects.
function globalPrototypeChecks(names: string[]) {
  // deno-lint-ignore no-explicit-any
  const global = globalThis as any;
  const outcome = (f: () => unknown) => {
    try {
      return String(f());
    } catch (error) {
      return (error as Error).name;
    }
  };
  const chain = [];
  for (
    let object = Object.getPrototypeOf(globalThis);
    object !== null;
    object = Object.getPrototypeOf(object)
  ) {
    chain.push(
      object === Object.prototype ? "Object" : object.constructor.name,
    );
  }
  const own = Object.getPrototypeOf(globalThis);
  return {
    setPrototypeOf: outcome(() => Object.setPrototypeOf(globalThis, {})),
    reflectSetPrototypeOf: outcome(() =>
      Reflect.setPrototypeOf(globalThis, {})
    ),
    setToCurrent: outcome(() => Reflect.setPrototypeOf(globalThis, own)),
    setToNull: outcome(() => Reflect.setPrototypeOf(globalThis, null)),
    chain,
    instanceOf: names.map((name) => globalThis instanceof global[name]),
    ownIsPrototype: own === global[names[0]].prototype,
    // All but EventTarget, which has a constructor.
    interfaces: names.slice(0, -1).map((name) => {
      const iface = global[name];
      const desc = Object.getOwnPropertyDescriptor(iface, "prototype")!;
      return [
        iface.prototype.constructor === iface,
        desc.writable,
        desc.enumerable,
        desc.configurable,
        outcome(() => new iface()),
        outcome(() => iface()),
      ];
    }),
    parents: names.slice(1).map((name, i) =>
      Object.getPrototypeOf(global[names[i]]) === global[name]
    ),
    toString: Object.prototype.toString.call(globalThis),
  };
}

function expectedGlobalPrototypeChecks(names: string[]) {
  return {
    setPrototypeOf: "TypeError",
    reflectSetPrototypeOf: "false",
    setToCurrent: "true",
    setToNull: "false",
    chain: [...names, "Object"],
    instanceOf: names.map(() => true),
    ownIsPrototype: true,
    interfaces: names.slice(0, -1).map(() => [
      true,
      false,
      false,
      false,
      "TypeError",
      "TypeError",
    ]),
    parents: names.slice(1).map(() => true),
    toString: `[object ${names[0]}]`,
  };
}

Deno.test(function windowGlobalPrototypeIsImmutable() {
  const names = ["Window", "EventTarget"];
  assertEquals(
    globalPrototypeChecks(names),
    expectedGlobalPrototypeChecks(names),
  );
});

Deno.test(async function workerGlobalPrototypeIsImmutable() {
  const names = [
    "DedicatedWorkerGlobalScope",
    "WorkerGlobalScope",
    "EventTarget",
  ];
  const source = `${globalPrototypeChecks.toString()}
    postMessage(globalPrototypeChecks(${JSON.stringify(names)}));`;
  assertEquals(
    await messageFromWorker(source),
    expectedGlobalPrototypeChecks(names),
  );
});

// (Ende only.) Ende has no insecure contexts, and lets every program share
// memory with its workers as a cross-origin isolated page may. `origin` is
// that of `location`, "null" for an opaque one such as a data: URL's.
Deno.test(async function windowOrWorkerGlobalScopeAttributeValues() {
  assertEquals([origin, isSecureContext, crossOriginIsolated], [
    "http://127.0.0.1:4545",
    true,
    true,
  ]);
  assertEquals(
    await messageFromWorker(
      "postMessage([origin, isSecureContext, crossOriginIsolated]);",
    ),
    ["null", true, true],
  );
});

// The operations of the global object have the length Web IDL gives them.
Deno.test(function globalOperationLengths() {
  assertEquals(
    [fetch.length, structuredClone.length],
    [1, 1],
  );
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
