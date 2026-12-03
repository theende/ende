// Copyright 2018-2026 the Deno authors. MIT license.
import {
  assertEquals,
  assertStringIncludes,
  assertThrows,
  exerciseRequest,
  internalRecordFieldNames,
  isInnerRequest,
  ownSymbolSlots,
  reachableThroughSymbols,
  receiversOfObjectPrototypeAccessors,
} from "./test_util.ts";

Deno.test(async function fromInit() {
  const req = new Request("http://foo/", {
    body: "ahoyhoy",
    method: "POST",
    headers: {
      "test-header": "value",
    },
  });

  assertEquals("ahoyhoy", await req.text());
  assertEquals(req.url, "http://foo/");
  assertEquals(req.headers.get("test-header"), "value");
});

Deno.test(function requestNonString() {
  const nonString = {
    toString() {
      return "http://foo/";
    },
  };
  // deno-lint-ignore ban-ts-comment
  // @ts-expect-error
  assertEquals(new Request(nonString).url, "http://foo/");
});

Deno.test(function methodNonString() {
  assertEquals(new Request("http://foo/", { method: undefined }).method, "GET");
});

Deno.test(function requestRelativeUrl() {
  assertEquals(
    new Request("relative-url").url,
    "http://127.0.0.1:4545/relative-url",
  );
});

Deno.test(async function cloneRequestBodyStream() {
  // hack to get a stream
  const stream =
    new Request("http://foo/", { body: "a test body", method: "POST" }).body;
  const r1 = new Request("http://foo/", {
    body: stream,
    method: "POST",
  });

  const r2 = r1.clone();

  const b1 = await r1.text();
  const b2 = await r2.text();

  assertEquals(b1, b2);
});

Deno.test(function customInspectFunction() {
  const request = new Request("https://example.com");
  assertEquals(
    Deno.inspect(request),
    `Request {
  bodyUsed: false,
  headers: Headers {},
  method: "GET",
  redirect: "follow",
  url: "https://example.com/"
}`,
  );
  assertStringIncludes(Deno.inspect(Request.prototype), "Request");
});

Deno.test(function requestConstructorTakeURLObjectAsParameter() {
  assertEquals(
    new Request(new URL("http://foo/")).url,
    "http://foo/",
  );
});

Deno.test(function requestDefaultProperties() {
  const req = new Request("http://foo/");
  assertEquals(req.cache, "default");
  assertEquals(req.credentials, "same-origin");
  assertEquals(req.integrity, "");
  assertEquals(req.keepalive, false);
  assertEquals(req.mode, "cors");
  assertEquals(req.referrer, "about:client");
  assertEquals(req.referrerPolicy, "");
});

Deno.test(function requestInitProperties() {
  const req = new Request("http://foo/", {
    cache: "no-store",
    credentials: "include",
    integrity: "sha256-abc",
    keepalive: true,
    mode: "no-cors",
    priority: "high",
    referrer: "http://example.com/",
    referrerPolicy: "no-referrer",
  });
  assertEquals(req.cache, "no-store");
  assertEquals(req.credentials, "include");
  assertEquals(req.integrity, "sha256-abc");
  assertEquals(req.keepalive, true);
  assertEquals(req.mode, "no-cors");
  assertEquals(req.referrer, "http://example.com/");
  assertEquals(req.referrerPolicy, "no-referrer");
});

Deno.test(function requestInvalidPriorityThrows() {
  assertThrows(
    () => new Request("http://foo/", { priority: "bogus" as RequestPriority }),
    TypeError,
  );
});

Deno.test(function requestReferrerEmptyString() {
  const req = new Request("http://foo/", { referrer: "" });
  assertEquals(req.referrer, "");
});

Deno.test(function requestReferrerAboutClient() {
  const req = new Request("http://foo/", { referrer: "about:client" });
  assertEquals(req.referrer, "about:client");
});

Deno.test(function requestModeNavigateThrows() {
  assertThrows(
    () => new Request("http://foo/", { mode: "navigate" }),
    TypeError,
  );
});

Deno.test(function requestOnlyIfCachedRequiresSameOrigin() {
  assertThrows(
    () => new Request("http://foo/", { cache: "only-if-cached" }),
    TypeError,
  );
  // Allowed when mode is same-origin.
  const req = new Request("http://foo/", {
    cache: "only-if-cached",
    mode: "same-origin",
  });
  assertEquals(req.cache, "only-if-cached");
  assertEquals(req.mode, "same-origin");
});

Deno.test(function requestPropertiesInheritedFromRequest() {
  const original = new Request("http://foo/", {
    cache: "no-store",
    credentials: "include",
    integrity: "sha256-abc",
    keepalive: true,
    mode: "no-cors",
    priority: "low",
    referrer: "http://example.com/",
    referrerPolicy: "origin",
  });
  const cloned = new Request(original);
  assertEquals(cloned.cache, "no-store");
  assertEquals(cloned.credentials, "include");
  assertEquals(cloned.integrity, "sha256-abc");
  assertEquals(cloned.keepalive, true);
  assertEquals(cloned.mode, "no-cors");
  assertEquals(cloned.referrer, "http://example.com/");
  assertEquals(cloned.referrerPolicy, "origin");
});

Deno.test(function requestCloneCopiesAllProperties() {
  const original = new Request("http://foo/", {
    cache: "force-cache",
    credentials: "omit",
    integrity: "sha384-xyz",
    keepalive: true,
    mode: "cors",
    priority: "high",
    referrer: "http://example.com/",
    referrerPolicy: "strict-origin",
  });
  const cloned = original.clone();
  assertEquals(cloned.cache, "force-cache");
  assertEquals(cloned.credentials, "omit");
  assertEquals(cloned.integrity, "sha384-xyz");
  assertEquals(cloned.keepalive, true);
  assertEquals(cloned.mode, "cors");
  assertEquals(cloned.referrer, "http://example.com/");
  assertEquals(cloned.referrerPolicy, "strict-origin");
});

Deno.test(function requestDoesNotExposeInnerRequest() {
  // The internal request record (method, header list, url list, body, client)
  // and the state the getters cache (url, method, headers, signal) must stay
  // out of reach of user code, for every way a Request is made.
  class TaggedRequest extends Request {}
  const original = new Request("http://foo/", {
    method: "POST",
    body: "hello",
    headers: { "x-test": "1" },
  });
  const requests = [
    original,
    original.clone(),
    new Request(original),
    new TaggedRequest("http://foo/", { headers: { "x-test": "1" } }),
  ];
  for (const request of requests) {
    // Fill the getters' caches first.
    void [request.url, request.method, request.headers, request.signal];
    assertEquals(ownSymbolSlots(request), []);
    assertEquals(reachableThroughSymbols(request).filter(isInnerRequest), []);
    assertEquals(request.url, "http://foo/");
    assertEquals(request.headers.get("x-test"), "1");
  }
  assertEquals(ownSymbolSlots(new Request("http://x")), []);
  // Only the public markers stay on the prototype; no internal accessors.
  const publicSymbols = [
    Symbol.toStringTag,
    Symbol.for("Deno.privateCustomInspect"),
    Symbol.for("Deno.nonSerializable"),
  ];
  const prototypeSymbols = Object.getOwnPropertySymbols(Request.prototype)
    .filter((symbol) => !publicSymbols.includes(symbol))
    .map((symbol) => symbol.description);
  assertEquals(prototypeSymbols, []);
});

Deno.test(function requestBrandDoesNotBypassConstructor() {
  // The WebIDL brand is an own symbol on every Request. Passing it back to
  // the constructor must not make a Request that skipped its setup.
  const brand = Object.getOwnPropertySymbols(new Request("http://x"))
    .find((symbol) => symbol.description === "[[webidl.brand]]")!;
  assertThrows(() => new Request(brand as unknown as string), TypeError);
  class BrandedRequest extends Request {
    constructor() {
      super(brand as unknown as string);
    }
  }
  assertThrows(() => new BrandedRequest(), TypeError);
});

Deno.test(function bodyUsedRejectsForgedBrandedObjects() {
  // An object that only carries the WebIDL brand is not a Request or a
  // Response, so reading bodyUsed on it throws, as reading body does.
  for (const Class of [Request, Response]) {
    const instance = Class === Request
      ? new Request("http://x")
      : new Response();
    const brand = Object.getOwnPropertySymbols(instance)
      .find((symbol) => symbol.description === "[[webidl.brand]]")!;
    const forged = Object.create(Class.prototype);
    forged[brand] = brand;
    assertThrows(() => forged.bodyUsed, TypeError);
    assertThrows(() => forged.body, TypeError);
    assertEquals(instance.bodyUsed, false);
  }
});

Deno.test(async function requestSubclassKeepsInternalState() {
  class TaggedRequest extends Request {
    tag = "tagged";
  }
  const request = new TaggedRequest("http://foo/", {
    method: "POST",
    body: "hello",
  });
  assertEquals(request.tag, "tagged");
  assertEquals(request.method, "POST");
  assertEquals(request.url, "http://foo/");
  const cloned = request.clone();
  assertEquals(await cloned.text(), "hello");
  assertEquals(await request.text(), "hello");
});

Deno.test(async function requestInternalsDoNotReachObjectPrototypeAccessors() {
  // A Request's internal record must not be handed to getters or setters
  // user code installs on Object.prototype for fields the record lacks.
  const userObjects = new WeakSet<object>();
  const init = { method: "POST", body: '{"a":1}' };
  userObjects.add(init);
  const seen = await receiversOfObjectPrototypeAccessors(
    internalRecordFieldNames,
    () => exerciseRequest(new Request("http://foo/", init)),
  );
  const leaked = seen.filter(({ receiver }) =>
    typeof receiver !== "object" || receiver === null ||
    !userObjects.has(receiver)
  ).map(({ name, receiver }) =>
    `${name} on ${(receiver as object)?.constructor?.name ?? "null-proto"}`
  );
  assertEquals(leaked, []);
});
