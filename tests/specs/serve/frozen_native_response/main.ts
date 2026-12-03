// Freezing a Response doesn't touch the state serve keeps for it: a frozen
// non-200 Response is sent as it is, and the server keeps serving.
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
console.log("onError saw:", JSON.stringify(errors));

await server.shutdown();

// A frozen 200 Response goes out through the fast path, which closes the
// request (running request.signal listeners) once, before it commits.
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
