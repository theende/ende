import { add } from "./vendor/lazy_sync/mod.ts";

console.log("imported");
const sum = add(1, 2);
console.log(sum, sum instanceof Promise);
console.log(add(3, 4));
