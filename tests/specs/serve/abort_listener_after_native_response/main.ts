// A request.signal "abort" listener (legacy abort fires it when the response
// is sent) must still be able to read the request after a non-200 response.
const seen = Promise.withResolvers<string[]>();

const server = Deno.serve(
  { hostname: "127.0.0.1", port: 0, onListen: () => {} },
  (req, info) => {
    req.signal.addEventListener("abort", () => {
      try {
        seen.resolve([
          new URL(req.url).pathname,
          String(req.headers.get("x-test")),
          info.remoteAddr.hostname,
        ]);
      } catch (err) {
        seen.resolve([(err as Error).name]);
      }
    });
    return new Response("created", { status: 201 });
  },
);

const res = await fetch(`http://127.0.0.1:${server.addr.port}/path`, {
  headers: { "x-test": "1" },
});
console.log("status:", res.status);
console.log("body:", await res.text());
let timer: number;
const listenerTimeout = new Promise<never>((_, reject) => {
  timer = setTimeout(
    () => reject(new Error("abort listener did not run within 5s")),
    5000,
  );
});
const saw = await Promise.race([seen.promise, listenerTimeout]);
clearTimeout(timer!);
console.log("listener saw:", saw.join(" "));

await server.shutdown();
