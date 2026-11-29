// deno-lint-ignore-file no-explicit-any
import { local, rawPost, shared, size } from "./vendor/sync/shared.ts";
import * as plain from "./vendor/plain/shared.ts";

// No SharedArrayBuffer crosses into or out of a sandbox, sync or async: a
// result, an argument (as such, as a view, inside an object or a Map), or
// the sandbox's own postMessage of one.
const tries: [string, () => unknown][] = [
  ["sync result", () => shared()],
  ["async result", () => plain.shared()],
  ["sync argument", () => size(new SharedArrayBuffer(8))],
  ["async argument", () => plain.size(new Int8Array(new SharedArrayBuffer(8)))],
  ["in an object", () => size({ buf: new SharedArrayBuffer(8) })],
  ["in a Map", () => size(new Map([["k", new SharedArrayBuffer(8)]]))],
];
for (const [what, call] of tries) {
  try {
    console.log(what, "crossed:", await call());
  } catch (e) {
    console.log(what, "refused:", (e as Error).message);
  }
}
for (const line of rawPost()) console.log("raw post:", line);
console.log("inside the sandbox:", local());
try {
  await import("./vendor/plain/constant.ts").then((m: any) => m.constant);
  console.log("constant crossed");
} catch (e) {
  console.log("constant refused:", (e as Error).message);
}
