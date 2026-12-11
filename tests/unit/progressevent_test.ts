// Copyright 2018-2026 the Deno authors. MIT license.
import { assertEquals, assertStrictEquals, assertThrows } from "./test_util.ts";

Deno.test(function progressEventConstruct() {
  const progressEventDefs = new ProgressEvent("progressEventType", {});
  assertEquals(progressEventDefs.lengthComputable, false);
  assertEquals(progressEventDefs.loaded, 0);
  assertEquals(progressEventDefs.total, 0);

  const progressEvent = new ProgressEvent("progressEventType", {
    lengthComputable: true,
    loaded: 123,
    total: 456,
  });
  assertEquals(progressEvent.lengthComputable, true);
  assertEquals(progressEvent.loaded, 123);
  assertEquals(progressEvent.total, 456);
});

// (Ende only.) The init dictionary is a ProgressEventInit: its members are
// read in Web IDL order and converted to boolean and double.
Deno.test(function progressEventInitIsConverted() {
  // deno-lint-ignore no-explicit-any
  const init: any = { lengthComputable: "hah", loaded: "2", total: 3.5 };
  const event = new ProgressEvent("progress", init);
  assertStrictEquals(event.lengthComputable, true);
  assertStrictEquals(event.loaded, 2);
  assertStrictEquals(event.total, 3.5);

  const negative = new ProgressEvent("progress", { loaded: -1, total: -5.5 });
  assertStrictEquals(negative.loaded, -1);
  assertStrictEquals(negative.total, -5.5);

  // deno-lint-ignore no-explicit-any
  const bubbles = new ProgressEvent("progress", { bubbles: "yes" } as any);
  assertStrictEquals(bubbles.bubbles, true);

  // double is finite.
  assertThrows(() => new ProgressEvent("progress", { loaded: NaN }), TypeError);
  assertThrows(
    () => new ProgressEvent("progress", { total: Infinity }),
    TypeError,
  );
  // deno-lint-ignore no-explicit-any
  assertThrows(() => new ProgressEvent("progress", 1 as any), TypeError);
});

Deno.test(function progressEventInitMemberOrder() {
  const read: string[] = [];
  const init = new Proxy({}, {
    get(_target, key) {
      if (typeof key === "string") read.push(key);
      return undefined;
    },
  });
  new ProgressEvent("progress", init);
  assertEquals(read, [
    "bubbles",
    "cancelable",
    "composed",
    "lengthComputable",
    "loaded",
    "total",
  ]);
});
