import { shout } from "./vendor/syncpkg/mod.ts";

const p: Promise<string> = shout("a");
console.log(p);
