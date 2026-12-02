// A frozen non-200 Response can't be sent; it must go to onError like any
// other handler failure, and the server must keep serving.
const errors: string[] = [];
let requests = 0;

const server = Deno.serve({
  hostname: "127.0.0.1",
  port: 0,
  onListen: () => {},
  onError: (err) => {
    errors.push((err as Error).name);
    return new Response("fallback", { status: 500 });
  },
}, () => {
  if (requests++ === 0) {
    return Object.freeze(new Response("x", { status: 201 }));
  }
  return new Response("ok");
});

const url = `http://127.0.0.1:${server.addr.port}/`;
const first = await fetch(url);
console.log("first:", first.status, await first.text());
const second = await fetch(url);
console.log("second:", second.status, await second.text());
console.log("onError saw:", errors.join(","));

await server.shutdown();

// A frozen 200 Response must reach onError before the request is closed, so
// request.signal listeners don't see the request end first.
const events: string[] = [];
const server2 = Deno.serve({
  hostname: "127.0.0.1",
  port: 0,
  onListen: () => {},
  onError: (err) => {
    events.push(`onError ${(err as Error).name}`);
    return new Response("fallback", { status: 500 });
  },
}, (req) => {
  req.signal.addEventListener("abort", () => events.push("abort"));
  return Object.freeze(new Response("x"));
});

const third = await fetch(`http://127.0.0.1:${server2.addr.port}/`);
console.log("frozen 200:", third.status, await third.text());
console.log("events:", events.join(", "));

await server2.shutdown();
