// deno-lint-ignore-file no-explicit-any
import { exposed, forge, hold, probe, seen } from "./vendor/none/probes.ts";

// A handle runs only the names its sender listed: a forged call to
// anything else (its constructor, toString, call, __proto__, `new` of a
// function) is refused.
const callback = () => Ende.readTextFileSync("secret.txt");
await hold(callback);
console.log(await forge());

// Through a stand-in the sandbox reaches only its own Function and global,
// and data sent as `__proto__` stays data.
const options = JSON.parse('{"__proto__": {"injected": "yes"}}');
options.ping = () => "pong";
console.log((await probe(callback, options)).join("\n"));
// The sandbox's pollution of the stand-ins' prototypes stays there.
console.log(
  "app:",
  ({} as any).polluted ?? "clean",
  ((() => {}) as any).polluted ?? "clean",
);
// And the app's doesn't reach the sandbox.
(Object.prototype as any).fromApp = "by the app";
(Function.prototype as any).fromApp = "by the app";
console.log("sandbox:", await seen());
delete (Object.prototype as any).fromApp;
delete (Function.prototype as any).fromApp;

// The other way round: an object the sandbox hands the app is made of the
// app's own objects.
const result = await exposed();
console.log(
  "app's own:",
  Object.getPrototypeOf(result) === Object.prototype,
  (result.ping as any).constructor === Function,
  (result.ping as any).constructor("return globalThis")() === globalThis,
  Object.hasOwn(result, "__proto__"),
  (result as any).injected,
  await (result.ping as any)(),
);
