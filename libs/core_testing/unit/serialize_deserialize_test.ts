// Copyright 2018-2026 the Deno authors. MIT license.
import {
  assert,
  assertArrayEquals,
  assertEquals,
  assertThrows,
  test,
} from "checkin:testing";

test(function testIssue20727() {
  // https://github.com/denoland/deno/issues/20727
  const ab = new ArrayBuffer(10);
  const transferList = [ab];
  Ende.core.serialize(
    { ab },
    { transferredArrayBuffers: transferList },
  );

  // The shared_array_buffer_store replaces this with a transfer token
  assertEquals(typeof transferList[0], "string");
});

test(function testIssue20727b() {
  const data = {
    array1: new Uint32Array([]),
    array2: new Float32Array([]),
  };
  const transferList = [
    data.array1.buffer,
    data.array2.buffer,
  ];
  const serializedMultipleTransferredBuffers = Ende.core.serialize(
    { id: 2, data },
    { transferredArrayBuffers: transferList },
  );

  // The shared_array_buffer_store replaces these with transfer tokens
  assertEquals(typeof transferList[0], "string");
  assertEquals(typeof transferList[1], "string");

  // should not throw
  Ende.core.deserialize(
    serializedMultipleTransferredBuffers,
    { transferredArrayBuffers: transferList },
  );
});

// A transferred buffer is taken by the random token serialize handed out,
// not by a sequential id that could name another isolate's buffer.
// (Ende only.)
test(function testTransferredArrayBufferNeedsItsToken() {
  const bytes = Ende.core.serialize(1);
  assertThrows(
    () => Ende.core.deserialize(bytes, { transferredArrayBuffers: [0] }),
    TypeError,
    "transfer token",
  );
});

test(function testEmptyString() {
  const emptyString = "";
  // 255 = SerializationTag::kVersion, 16 = V8 14.9 wire format version,
  // 34 = "kOneByteString", 0 = length
  const emptyStringSerialized = [255, 16, 34, 0];
  assertArrayEquals(
    Ende.core.serialize(emptyString),
    emptyStringSerialized,
  );
  assertEquals(
    Ende.core.deserialize(
      new Uint8Array(emptyStringSerialized),
    ),
    emptyString,
  );
});

test(function testPrimitiveArray() {
  const primitiveValueArray = ["test", "a", null, undefined];
  // deno-fmt-ignore
  const primitiveValueArraySerialized = [
    255, 16, 65, 4, 34, 4, 116, 101, 115, 116,
    34, 1, 97, 48, 95, 36, 0, 4,
  ];
  assertArrayEquals(
    Ende.core.serialize(primitiveValueArray),
    primitiveValueArraySerialized,
  );
  assertArrayEquals(
    Ende.core.deserialize(
      new Uint8Array(primitiveValueArraySerialized),
    ),
    primitiveValueArray,
  );
});

test(function testCircularObject() {
  const circularObject = { test: null as unknown, test2: "dd", test3: "aa" };
  circularObject.test = circularObject;
  // deno-fmt-ignore
  const circularObjectSerialized = [
    255, 16, 111, 34, 4, 116, 101, 115,
    116, 94, 0, 34, 5, 116, 101, 115,
    116, 50, 34, 2, 100, 100, 34, 5,
    116, 101, 115, 116, 51, 34, 2, 97,
    97, 123, 3,
  ];
  assertArrayEquals(
    Ende.core.serialize(circularObject),
    circularObjectSerialized,
  );

  const deserializedCircularObject = Ende.core.deserialize(
    new Uint8Array(circularObjectSerialized),
  );
  assertEquals(deserializedCircularObject.test, deserializedCircularObject);
});

test(function structuredClone() {
  const primitiveValueArray = ["test", "a", null, undefined];
  assertArrayEquals(
    Ende.core.structuredClone(primitiveValueArray),
    primitiveValueArray,
  );

  const circularObject = { test: null as unknown, test2: "dd", test3: "aa" };
  circularObject.test = circularObject;
  const cloned = Ende.core.structuredClone(circularObject);
  assertEquals(cloned.test, cloned);
  assertEquals(cloned.test2, circularObject.test2);
  assertEquals(cloned.test3, circularObject.test3);
});

test(function cloneableResourceStructuredClone() {
  // Create a class that supports structured cloning via hostObjectBrand
  class MyCloneable {
    value: string;
    constructor(value: string) {
      this.value = value;
      // deno-lint-ignore no-this-alias
      const self = this;
      this[Ende.core.hostObjectBrand] = () => ({
        type: "MyCloneable",
        value: self.value,
      });
    }
  }

  Ende.core.registerCloneableResource(
    "MyCloneable",
    (data: { value: string }) => new MyCloneable(data.value),
  );

  const original = new MyCloneable("hello");
  const cloned = Ende.core.structuredClone(original);

  assert(cloned instanceof MyCloneable);
  assertEquals(cloned.value, "hello");
  assert(cloned !== original);
});

test(function cloneableResourceSerializeDeserialize() {
  // Use a different name to avoid duplicate registration
  class AnotherCloneable {
    data: number;
    constructor(data: number) {
      this.data = data;
      // deno-lint-ignore no-this-alias
      const self = this;
      this[Ende.core.hostObjectBrand] = () => ({
        type: "AnotherCloneable",
        data: self.data,
      });
    }
  }

  Ende.core.registerCloneableResource(
    "AnotherCloneable",
    (d: { data: number }) => new AnotherCloneable(d.data),
  );

  const original = new AnotherCloneable(42);
  const serialized = Ende.core.serialize(original);
  const deserialized = Ende.core.deserialize(serialized, {
    deserializers: Ende.core.getCloneableDeserializers(),
  });

  assert(deserialized instanceof AnotherCloneable);
  assertEquals(deserialized.data, 42);
});

test(function cloneableResourceNestedInObject() {
  class NestedCloneable {
    name: string;
    constructor(name: string) {
      this.name = name;
      // deno-lint-ignore no-this-alias
      const self = this;
      this[Ende.core.hostObjectBrand] = () => ({
        type: "NestedCloneable",
        name: self.name,
      });
    }
  }

  Ende.core.registerCloneableResource(
    "NestedCloneable",
    (d: { name: string }) => new NestedCloneable(d.name),
  );

  const obj = {
    foo: "bar",
    nested: new NestedCloneable("test"),
    num: 123,
  };

  const cloned = Ende.core.structuredClone(obj);

  assertEquals(cloned.foo, "bar");
  assertEquals(cloned.num, 123);
  assert(cloned.nested instanceof NestedCloneable);
  assertEquals(cloned.nested.name, "test");
});

test(function cloneableResourceDuplicateRegistrationThrows() {
  Ende.core.registerCloneableResource("DuplicateTest", () => {});
  assertThrows(
    () => Ende.core.registerCloneableResource("DuplicateTest", () => {}),
    Error,
    "already registered",
  );
});
