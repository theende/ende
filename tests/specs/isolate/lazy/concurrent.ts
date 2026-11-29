import { one, two } from "./vendor/lazy/slow.ts";

console.log("imported");
const results = await Promise.all([one(), two(), one(), two()]);
console.log(results.join(","));
console.log(await one());
