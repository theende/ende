import { hello } from "./vendor/lazy/mod.ts";

console.log("imported", hello.name, typeof hello);
console.log("calling");
console.log(await hello("world"));
console.log(await hello("again"));
