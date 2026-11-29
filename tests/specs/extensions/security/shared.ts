import { rawPost, shared, take } from "extension:@sec/shared";

// No SharedArrayBuffer crosses into or out of an extension either.
for (
  const [what, call] of [
    ["result", () => shared()],
    ["argument", () => take(new SharedArrayBuffer(8))],
    ["view", () => take({ view: new Uint8Array(new SharedArrayBuffer(8)) })],
  ] as const
) {
  try {
    console.log(what, "crossed:", await call());
  } catch (e) {
    console.log(what, "refused:", (e as Error).message);
  }
}
console.log("raw post:", await rawPost());
