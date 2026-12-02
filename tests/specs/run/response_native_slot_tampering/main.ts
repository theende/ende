// Moving or keeping Response internal state around must not crash the
// process, whatever user code does to the Response's own properties.

declare const gc: (opts?: object) => void;

function readHeaders(read: () => Headers) {
  try {
    if (!(read() instanceof Headers)) throw new Error("expected Headers");
  } catch (err) {
    if (!(err instanceof TypeError)) throw err;
  }
}

async function collectGarbage() {
  for (let i = 0; i < 3; i++) {
    gc({ type: "major", execution: "sync" });
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

function responseCopiedSlotsDoNotDoubleRelease() {
  const first = new Response("first", { status: 201 });
  const second = new Response("second", { status: 201 });
  for (const key of Object.getOwnPropertySymbols(first)) {
    // deno-lint-ignore no-explicit-any
    (second as any)[key] = (first as any)[key];
  }
  for (let i = 0; i < 2; i++) {
    readHeaders(() => first.headers);
    readHeaders(() => second.headers);
  }
}

function responseProxyHeadersRepeatIsSafe() {
  const response = new Response("proxied", { status: 201 });
  const proxy = new Proxy(response, { set: () => true });
  for (let i = 0; i < 2; i++) {
    readHeaders(() => Reflect.get(Response.prototype, "headers", proxy));
  }
}

responseCopiedSlotsDoNotDoubleRelease();
await collectGarbage();
responseProxyHeadersRepeatIsSafe();
await collectGarbage();
// The trailers helper took a raw request pointer; it no longer exists.
// deno-lint-ignore no-explicit-any
console.log(typeof (Ende as any)[Ende.internal].addTrailers);
console.log("ok");
