import { relink } from "./sandboxed/mod.ts";
import { load } from "./show.ts";

for (const line of await relink()) console.log(line);
console.log("linked/x:", await load("./linked/x"));
console.log("store/y:", await load("./store/y"));
