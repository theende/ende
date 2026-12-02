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
