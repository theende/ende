import * as lazy from "./vendor/lazy/mod.ts";

console.log("imported", Object.keys(lazy).join(","));
console.log(await lazy.hello("ns"), await lazy.twice(4));
