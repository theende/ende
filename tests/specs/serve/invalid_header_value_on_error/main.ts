// A header value Headers accepts but the response writers can't send (a
// control byte) must go to onError, and the server must keep serving. With
// OpenTelemetry on, every request takes the generic serve callback.
const errors: string[] = [];
const server = Deno.serve({
  hostname: "127.0.0.1",
  port: 0,
  onListen: () => {},
  onError: (err) => {
    errors.push((err as Error).name);
    return new Response("fallback", { status: 500 });
  },
}, (req) => {
  if (new URL(req.url).pathname === "/bad") {
    return new Response("x", { headers: { "x-a": "a\x01b" } });
  }
  return new Response("ok");
});

const url = `http://127.0.0.1:${server.addr.port}`;
const bad = await fetch(`${url}/bad`);
console.log("bad:", bad.status, await bad.text());
const next = await fetch(`${url}/`);
console.log("next:", next.status, await next.text());
console.log("onError saw:", JSON.stringify(errors));
await server.shutdown();
