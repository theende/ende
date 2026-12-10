// Copyright 2018-2026 the Deno authors. MIT license.
// deno-lint-ignore-file no-explicit-any

import { assert, assertEquals, assertThrows } from "./test_util.ts";

// (Ende only.) localStorage and sessionStorage are Web IDL readonly
// attributes: they have no setter, so assigning to them in strict code (this
// module) throws, and the value doesn't change.
Deno.test({ permissions: "none" }, function webStoragesReadonly() {
  assertThrows(() => {
    globalThis.localStorage = 1 as any;
  }, TypeError);
  assertThrows(() => {
    globalThis.sessionStorage = 1 as any;
  }, TypeError);
  assert(globalThis.localStorage instanceof globalThis.Storage);
  assert(globalThis.sessionStorage instanceof globalThis.Storage);
});

Deno.test(function webstorageSizeLimit() {
  localStorage.clear();
  assertThrows(
    () => {
      localStorage.setItem("k", "v".repeat(15 * 1024 * 1024));
    },
    Error,
    "Exceeded maximum storage size",
  );
  assertEquals(localStorage.getItem("k"), null);
  assertThrows(
    () => {
      localStorage.setItem("k".repeat(15 * 1024 * 1024), "v");
    },
    Error,
    "Exceeded maximum storage size",
  );
  assertThrows(
    () => {
      localStorage.setItem(
        "k".repeat(5 * 1024 * 1024),
        "v".repeat(5 * 1024 * 1024),
      );
    },
    Error,
    "Exceeded maximum storage size",
  );
});

Deno.test(function webstorageProxy() {
  localStorage.clear();
  localStorage.foo = "foo";
  assertEquals(localStorage.foo, "foo");
  const symbol = Symbol("bar");
  localStorage[symbol as any] = "bar";
  assertEquals(localStorage[symbol as any], "bar");
  assertEquals(symbol in localStorage, true);
});

Deno.test(function webstorageConstructorName() {
  assertEquals(localStorage.constructor.name, "Storage");
  assertEquals(sessionStorage.constructor.name, "Storage");
});

Deno.test(function webstorageGetOwnPropertyDescriptorSymbol() {
  localStorage.clear();
  Object.getOwnPropertyDescriptor(localStorage, Symbol("foo"));
});

// (Ende only.) The quota counts the UTF-8 bytes of every key and value, and
// setItem reads the running total from one row that SQLite triggers keep up
// to date. Filling the storage used to rescan every page on each setItem,
// which took over 10 s on a debug build.
const QUOTA = 10 * 1024 * 1024;
const FILL_VALUE = "x".repeat(1024);

// Sets 1 KiB items until the quota is hit; returns how many fit and the
// QuotaExceededError thrown.
function fillToQuota(storage: Storage): { count: number; error: unknown } {
  storage.clear();
  let count = 0;
  while (true) {
    try {
      storage.setItem("name" + (count + 1), FILL_VALUE + (count + 1));
    } catch (error) {
      return { count, error };
    }
    count++;
  }
}

function storedBytes(storage: Storage): number {
  const encoder = new TextEncoder();
  let bytes = 0;
  for (let i = 0; i < storage.length; i++) {
    const key = storage.key(i)!;
    bytes += encoder.encode(key).length +
      encoder.encode(storage.getItem(key)!).length;
  }
  return bytes;
}

function assertQuotaExceeded(error: unknown) {
  assert(error instanceof QuotaExceededError);
  assert(error instanceof DOMException);
  assertEquals(error.name, "QuotaExceededError");
  assertEquals(error.message, "Exceeded maximum storage size");
}

for (
  const [name, storage] of [["local", localStorage], [
    "session",
    sessionStorage,
  ]] as const
) {
  Deno.test(`webstorageFillToQuotaIsFast_${name}`, function () {
    const start = performance.now();
    const { count, error } = fillToQuota(storage);
    const elapsed = performance.now() - start;
    try {
      assertQuotaExceeded(error);
      // Every byte of the quota is usable: the last item didn't fit.
      const bytes = storedBytes(storage);
      assert(bytes <= QUOTA, `${bytes} bytes stored`);
      assert(bytes > QUOTA - 1100, `only ${bytes} bytes stored`);
      assert(count > 10_000, `only ${count} items fit`);
      // Linear work: 0.2-0.8 s on a debug build. The old quadratic check
      // took 8-13 s there, and 5-6 s even with an optimised SQLite.
      assert(elapsed < 5_000, `filling took ${elapsed.toFixed(0)} ms`);
    } finally {
      storage.clear();
    }
  });
}

Deno.test(function webstorageRemoveItemFreesQuota() {
  const { count, error } = fillToQuota(localStorage);
  try {
    assertQuotaExceeded(error);
    localStorage.removeItem("name1");
    localStorage.removeItem("name2");
    localStorage.setItem("again", FILL_VALUE);
    assertEquals(localStorage.length, count - 1);
  } finally {
    localStorage.clear();
  }
});

Deno.test(function webstorageClearFreesQuota() {
  const { error } = fillToQuota(localStorage);
  try {
    assertQuotaExceeded(error);
    localStorage.clear();
    localStorage.setItem("big", "v".repeat(QUOTA - 100));
    assertEquals(localStorage.getItem("big")!.length, QUOTA - 100);
  } finally {
    localStorage.clear();
  }
});

Deno.test(function webstorageReplaceItemAtQuota() {
  const { error } = fillToQuota(localStorage);
  try {
    assertQuotaExceeded(error);
    // Replacing an item counts its old size as freed.
    localStorage.setItem("name1", "short");
    localStorage.setItem("name1", FILL_VALUE + "1");
    assertEquals(localStorage.getItem("name1"), FILL_VALUE + "1");
    assertThrows(
      () => localStorage.setItem("name1", FILL_VALUE + FILL_VALUE),
      QuotaExceededError,
      "Exceeded maximum storage size",
    );
    assertEquals(localStorage.getItem("name1"), FILL_VALUE + "1");
  } finally {
    localStorage.clear();
  }
});
