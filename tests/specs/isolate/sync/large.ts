import { echo, make, size } from "./vendor/sync/mod.ts";

// Large arguments and results cross as they do for async calls.
console.log(size(new Uint8Array(64 * 1024 * 1024).fill(1)));
console.log(make(32 * 1024 * 1024).reduce((a, b) => a + b, 0));
console.log(echo("x".repeat(16 * 1024 * 1024)).length);
const list = Array.from({ length: 200_000 }, (_, i) => ({ i, name: `n${i}` }));
const back = echo(list);
console.log(back.length, back[199_999].name);
