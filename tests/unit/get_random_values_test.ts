// Copyright 2018-2026 the Deno authors. MIT license.
import {
  assertEquals,
  assertNotEquals,
  assertStrictEquals,
  assertThrows,
} from "./test_util.ts";

Deno.test(function getRandomValuesInt8Array() {
  const arr = new Int8Array(32);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Int8Array(32));
});

Deno.test(function getRandomValuesUint8Array() {
  const arr = new Uint8Array(32);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Uint8Array(32));
});

Deno.test(function getRandomValuesUint8ClampedArray() {
  const arr = new Uint8ClampedArray(32);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Uint8ClampedArray(32));
});

Deno.test(function getRandomValuesInt16Array() {
  const arr = new Int16Array(4);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Int16Array(4));
});

Deno.test(function getRandomValuesUint16Array() {
  const arr = new Uint16Array(4);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Uint16Array(4));
});

Deno.test(function getRandomValuesInt32Array() {
  const arr = new Int32Array(8);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Int32Array(8));
});

Deno.test(function getRandomValuesBigInt64Array() {
  const arr = new BigInt64Array(8);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new BigInt64Array(8));
});

Deno.test(function getRandomValuesUint32Array() {
  const arr = new Uint32Array(8);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new Uint32Array(8));
});

Deno.test(function getRandomValuesBigUint64Array() {
  const arr = new BigUint64Array(8);
  crypto.getRandomValues(arr);
  assertNotEquals(arr, new BigUint64Array(8));
});

Deno.test(function getRandomValuesReturnValue() {
  const arr = new Uint32Array(8);
  const rtn = crypto.getRandomValues(arr);
  assertNotEquals(arr, new Uint32Array(8));
  assertStrictEquals(rtn, arr);
});

// (Ende only.) Web IDL rejects an argument that isn't an ArrayBufferView with a
// TypeError; only an ArrayBufferView that isn't an integer array is a
// TypeMismatchError.
Deno.test(function getRandomValuesArgumentErrors() {
  // deno-lint-ignore no-explicit-any
  const getRandomValues = crypto.getRandomValues.bind(crypto) as any;
  for (const value of [null, undefined, 1, "a", {}, [1], new ArrayBuffer(8)]) {
    assertThrows(() => getRandomValues(value), TypeError);
  }
  for (const value of [new Float32Array(1), new DataView(new ArrayBuffer(1))]) {
    const err = assertThrows(() => getRandomValues(value), DOMException);
    assertEquals(err.name, "TypeMismatchError");
  }
});
