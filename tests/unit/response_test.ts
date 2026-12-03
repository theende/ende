// Copyright 2018-2026 the Deno authors. MIT license.
import {
  assert,
  assertEquals,
  assertStringIncludes,
  assertThrows,
  exerciseResponse,
  internalResponseFieldNames,
  isInnerResponse,
  reachableThroughSymbols,
  receiversOfObjectPrototypeAccessors,
  responseSymbolSlots,
} from "./test_util.ts";

Deno.test(async function responseText() {
  const response = new Response("hello world");
  const textPromise = response.text();
  assert(textPromise instanceof Promise);
  const text = await textPromise;
  assert(typeof text === "string");
  assertEquals(text, "hello world");
});

Deno.test(async function responseArrayBuffer() {
  const response = new Response(new Uint8Array([1, 2, 3]));
  const arrayBufferPromise = response.arrayBuffer();
  assert(arrayBufferPromise instanceof Promise);
  const arrayBuffer = await arrayBufferPromise;
  assert(arrayBuffer instanceof ArrayBuffer);
  assertEquals(new Uint8Array(arrayBuffer), new Uint8Array([1, 2, 3]));
});

Deno.test(async function responseJson() {
  const response = new Response('{"hello": "world"}');
  const jsonPromise = response.json();
  assert(jsonPromise instanceof Promise);
  const json = await jsonPromise;
  assert(json instanceof Object);
  assertEquals(json, { hello: "world" });
});

Deno.test(async function responseBlob() {
  const response = new Response(new Uint8Array([1, 2, 3]));
  const blobPromise = response.blob();
  assert(blobPromise instanceof Promise);
  const blob = await blobPromise;
  assert(blob instanceof Blob);
  assertEquals(blob.size, 3);
  assertEquals(await blob.arrayBuffer(), new Uint8Array([1, 2, 3]).buffer);
});

Deno.test(async function responseFormData() {
  const input = new FormData();
  input.append("hello", "world");
  const response = new Response(input);
  const contentType = response.headers.get("content-type")!;
  assert(contentType.startsWith("multipart/form-data"));
  const formDataPromise = response.formData();
  assert(formDataPromise instanceof Promise);
  const formData = await formDataPromise;
  assert(formData instanceof FormData);
  assertEquals([...formData], [...input]);
});

Deno.test(function responseInvalidInit() {
  // deno-lint-ignore ban-ts-comment
  // @ts-expect-error
  assertThrows(() => new Response("", 0));
  assertThrows(() => new Response("", { status: 0 }));
  // deno-lint-ignore ban-ts-comment
  // @ts-expect-error
  assertThrows(() => new Response("", { status: null }));
});

Deno.test(function responseNullInit() {
  // deno-lint-ignore ban-ts-comment
  // @ts-expect-error
  const response = new Response("", null);
  assertEquals(response.status, 200);
});

Deno.test(function customInspectFunction() {
  const response = new Response();
  assertEquals(
    Deno.inspect(response),
    `Response {
  body: null,
  bodyUsed: false,
  headers: Headers {},
  ok: true,
  redirected: false,
  status: 200,
  statusText: "",
  url: ""
}`,
  );
  assertStringIncludes(Deno.inspect(Response.prototype), "Response");
});

Deno.test(async function responseBodyUsed() {
  const response = new Response("body");
  assert(!response.bodyUsed);
  await response.text();
  assert(response.bodyUsed);
  // .body getter is needed so we can test the faulty code path
  response.body;
  assert(response.bodyUsed);
});

Deno.test(function responseRejectsHeaderValueWithNewline() {
  assertThrows(
    () => new Response("x", { headers: { "content-type": "a\r\nb" } }),
    TypeError,
  );
  assertThrows(
    () => Response.json({}, { headers: { "content-type": "a\r\nb" } }),
    TypeError,
  );
});

Deno.test(function responseDoesNotExposeInternalState() {
  // The internal response record and the state serve's fast paths read must
  // stay out of reach of user code, for every way a Response is made.
  class TaggedResponse extends Response {}
  const original = new Response("hello", {
    status: 201,
    headers: { "x-test": "1" },
  });
  const responses = [
    new Response(),
    new Response("hello"),
    new Response(new Uint8Array([1, 2])),
    new Response("hello", { headers: { "content-type": "text/plain" } }),
    original,
    original.clone(),
    Response.json({ a: 1 }),
    Response.json({ a: 1 }, { status: 202 }),
    Response.error(),
    Response.redirect("http://foo/", 301),
    new TaggedResponse("hello", { status: 203 }),
  ];
  for (const response of responses) {
    assertEquals(responseSymbolSlots(response), []);
    assertEquals(reachableThroughSymbols(response).filter(isInnerResponse), []);
  }
  assertEquals(original.status, 201);
  assertEquals(original.headers.get("x-test"), "1");
  assertEquals(responses[10].status, 203);
});

Deno.test(function responseBrandDoesNotBypassConstructor() {
  // The WebIDL brand is an own symbol on every Response. Passing it back to
  // the constructor must not make a Response that skipped its setup.
  const brand = Object.getOwnPropertySymbols(new Response())[0];
  assertThrows(() => new Response(brand as unknown as BodyInit), TypeError);
});

Deno.test(async function responseSubclassKeepsInternalState() {
  class TaggedResponse extends Response {
    tag = "tagged";
  }
  const response = new TaggedResponse("hello", { status: 201 });
  assertEquals(response.tag, "tagged");
  assertEquals(response.status, 201);
  const cloned = response.clone();
  assertEquals(await cloned.text(), "hello");
  assertEquals(await response.text(), "hello");
});

Deno.test(async function frozenResponseKeepsWorking() {
  const response = Object.freeze(Response.json({ a: 1 }));
  assertEquals(response.headers.get("content-type"), "application/json");
  assertEquals(await response.json(), { a: 1 });
});

Deno.test(async function responseInternalsDoNotReachObjectPrototypeAccessors() {
  // A Response's internal record must not be handed to getters or setters
  // user code installs on Object.prototype for fields the record lacks.
  const userObjects = new WeakSet<object>();
  const init = { status: 201, headers: { "x-test": "1" } };
  userObjects.add(init);
  userObjects.add(init.headers);
  const data = { a: 1 };
  userObjects.add(data);
  const seen = await receiversOfObjectPrototypeAccessors(
    internalResponseFieldNames,
    async () => {
      await exerciseResponse(new Response('{"a":1}', init));
      await exerciseResponse(new Response('{"a":1}'));
      await exerciseResponse(Response.json(data));
      await exerciseResponse(Response.json(data, init));
      void [Response.error().type, Response.redirect("http://foo/").status];
    },
  );
  const leaked = seen.filter(({ receiver }) =>
    typeof receiver !== "object" || receiver === null ||
    !userObjects.has(receiver)
  ).map(({ name, receiver }) =>
    `${name} on ${(receiver as object)?.constructor?.name ?? "null-proto"}`
  );
  assertEquals(leaked, []);
});
