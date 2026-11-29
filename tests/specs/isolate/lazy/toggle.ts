import { hello } from "./vendor/lazy/mod.ts";

console.log("imported");
console.log(await hello("pin"));
