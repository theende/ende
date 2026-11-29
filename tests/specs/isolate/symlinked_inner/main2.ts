import { viaA } from "./vendor/a/mod.ts";

// ...and from the outer package, nested in its sandbox.
console.log("app -> a -> b:", await viaA());
