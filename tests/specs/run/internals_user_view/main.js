const internals = Ende[Ende.internal];
const touched = [];

function plant(name, value) {
  try {
    internals[name] = value;
  } catch {
    // A frozen view refuses the write.
  }
}

// Read when fetch first loads. Load it now, before `Ende.serve` loads
// telemetry. Port 1 is refused before any connection is made.
plant(
  "__telemetry",
  new Proxy({}, {
    get() {
      touched.push("__telemetry");
    },
  }),
);
await fetch("http://127.0.0.1:1/").catch(() => {});

const ac = new AbortController();
const server = Ende.serve(
  { port: 0, signal: ac.signal, onListen() {} },
  (request) => {
    if (new URL(request.url).pathname === "/ok") return new Response("ok");
    throw new Error("handler failed");
  },
);
const origin = `http://localhost:${server.addr.port}`;

// Keys internal code reads before anything sets them must not come from
// `Object.prototype` either.
Object.defineProperty(Object.prototype, "__inspectorNetwork", {
  configurable: true,
  get() {
    touched.push("Object.prototype.__inspectorNetwork");
    return undefined;
  },
});
let response = await fetch(`${origin}/ok`);
console.log("ok:", response.status, await response.text());
delete Object.prototype.__inspectorNetwork;

// Called by `Ende.serve`'s default error handler.
plant("log", () => touched.push("log"));
// Read by fetch on every request.
plant("__inspectorNetwork", {
  isEnabled() {
    touched.push("__inspectorNetwork");
    return false;
  },
});
// Loaded lazily, the first time it's read.
const fakeCronHelper = () => "planted";
plant("formatToCronSchedule", fakeCronHelper);

response = await fetch(`${origin}/fail`);
console.log("fail:", response.status);
await response.body?.cancel();
ac.abort();
await server.finished;

console.log(
  "cron helper:",
  internals.formatToCronSchedule === fakeCronHelper
    ? "planted"
    : typeof internals.formatToCronSchedule,
);
console.log("touched:", JSON.stringify(touched));
