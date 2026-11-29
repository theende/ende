import { readHere, viaA } from "./vendor/a/mod.ts";
import { inside, readData } from "./vendor/a/b/mod.ts";

// Code in ./vendor/a/b/ runs under the inner rule, however the rules are
// written: from the app with its own grant, from ./vendor/a/ nested in the
// outer sandbox, and its own modules inside it.
console.log("a:", await readHere());
console.log("app -> b:", await readData());
console.log("app -> a -> b:", await viaA());
console.log("b -> b:", await inside());
