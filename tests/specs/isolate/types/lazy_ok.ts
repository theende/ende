import { shout } from "./vendor/lazypkg/mod.ts";
import type { Gadget } from "./vendor/lazypkg/mod.ts";

const gadget: Gadget | undefined = undefined;
console.log(await shout("a"), gadget);
