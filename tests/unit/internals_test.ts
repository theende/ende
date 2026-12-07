// Copyright 2018-2026 the Deno authors. MIT license.
import { assert, assertEquals, assertThrows } from "./test_util.ts";

Deno.test(function internalsExists() {
  const {
    inspectArgs,
    // @ts-expect-error TypeScript (as of 3.7) does not support indexing namespaces by symbol
  } = Deno[Deno.internal];
  assert(!!inspectArgs);
});

Deno.test(function upgradeHttpRawIsNotExposed() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  assert(!("upgradeHttpRaw" in Deno[Deno.internal]));
});

Deno.test(function evalContextRefusesInternalSpecifiers() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const { core } = Deno[Deno.internal];
  for (
    const specifier of [
      "ext:core/ops",
      "EXT:core/ops",
      "node:fs",
      "checkin:testing",
    ]
  ) {
    assertThrows(
      () => core.evalContext("1 + 1", specifier),
      TypeError,
      "internal",
    );
  }
});

Deno.test(function evalContextAcceptsOrdinarySpecifiers() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const { core } = Deno[Deno.internal];
  const [result, error] = core.evalContext("1 + 1", "file:///eval.js");
  assertEquals(error, null);
  assertEquals(result, 2);
});

// `transferredArrayBuffers` moves buffers through a store every isolate
// shares, so user code can't name entries there. (Ende only.)
Deno.test(function userVisibleCoreRefusesTransferredArrayBuffers() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const { core } = Deno[Deno.internal];
  const buffer = new ArrayBuffer(8);
  assertThrows(
    () => core.serialize(buffer, { transferredArrayBuffers: [buffer] }),
    TypeError,
    "transferredArrayBuffers",
  );
  assertEquals(buffer.byteLength, 8);
  const bytes = core.serialize(1);
  assertThrows(
    () => core.deserialize(bytes, { transferredArrayBuffers: [] }),
    TypeError,
    "transferredArrayBuffers",
  );
  assertEquals(core.deserialize(bytes), 1);
});

// A SharedArrayBuffer is serialized as an entry in that store too.
// (Ende only.)
Deno.test(function userVisibleCoreKeepsSharedArrayBuffersOutOfTheStore() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const { core } = Deno[Deno.internal];
  assertThrows(
    () => core.serialize(new SharedArrayBuffer(8)),
    Error,
    "could not be cloned",
  );
});

// User code can't swap out `Ende[Ende.internal]` or the symbol naming it.
// (Ende only.)
Deno.test(function internalPropertiesAreLocked() {
  // @ts-expect-error `Deno.internal` isn't in the public types
  for (const key of ["internal", Deno.internal]) {
    const descriptor = Object.getOwnPropertyDescriptor(Deno, key)!;
    assertEquals(descriptor.writable, false);
    assertEquals(descriptor.configurable, false);
  }
});

// What user code sees is a frozen view. Hooks internal code calls stay on a
// private object it can't reach. (Ende only.)
Deno.test(function userViewOfInternalsIsFrozen() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const internals = Deno[Deno.internal];
  assert(Object.isFrozen(internals));
  for (const name of ["log", "__telemetry", "__telemetryUtil"]) {
    assert(!(name in internals), name);
  }
  assertThrows(() => {
    internals.log = () => {};
  }, TypeError);
  assertThrows(() => {
    internals.getCachedAbortSignal = () => {};
  }, TypeError);
  assertEquals(typeof internals.getCachedAbortSignal, "function");
});

// Code that reads internals through the `Ende` global (extension and sandbox
// proxy modules, the test runner) gets the real namespace. `Deno` stays
// deletable, as upstream. (Ende only.)
Deno.test(function endeGlobalIsLocked() {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, "Ende")!;
  assertEquals(descriptor.writable, false);
  assertEquals(descriptor.configurable, false);
  assertThrows(() => {
    Object.defineProperty(globalThis, "Ende", { value: {} });
  }, TypeError);
  assertEquals(
    Object.getOwnPropertyDescriptor(globalThis, "Deno")!.configurable,
    true,
  );
});

// What the view hands out that other code reads from is frozen too.
// (Ende only.)
Deno.test(function userViewObjectsAreFrozen() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const internals = Deno[Deno.internal];
  for (const name of ["core", "extensions", "sandboxes", "webidl"]) {
    assert(Object.isFrozen(internals[name]), name);
  }
  for (const name of ["core", "extensions", "sandboxes"]) {
    assertEquals(Object.getPrototypeOf(internals[name]), null, name);
  }
});

// The desktop constructors call the stored event-target setter and trust the
// stored brand, so the op must reject a non-function setter and a second call
// instead of letting user code swap them in. (Ende only.)
Deno.test(function desktopInitRejectsBadSetterAndSecondCall() {
  // @ts-expect-error TypeScript does not support indexing namespaces by symbol
  const { op_desktop_init } = Deno[Deno.internal].core.ops;
  assertThrows(() => op_desktop_init({}, 1), TypeError);
  op_desktop_init(Symbol("brand"), () => {});
  assertThrows(
    () => op_desktop_init(Symbol("other"), () => {}),
    TypeError,
    "already been called",
  );
});
