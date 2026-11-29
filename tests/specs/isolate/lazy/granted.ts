import { read } from "./vendor/reads/mod.ts";

console.log("imported");
console.log(await read("data/a.txt"));
