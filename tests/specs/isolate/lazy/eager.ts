import { hello } from "./vendor/eager/mod.ts";

console.log("imported");
console.log(await hello("world"));
