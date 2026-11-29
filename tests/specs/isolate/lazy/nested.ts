import { viaInner } from "./vendor/outer/mod.ts";

console.log("imported");
console.log(await viaInner("abc"));
