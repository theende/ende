import { read } from "./vendor/reads/mod.ts";

console.log("imported");
await Ende.permissions.revoke({ name: "read" });
console.log("revoked");
console.log(await read("data/a.txt"));
