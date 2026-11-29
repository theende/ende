import { Gadget, later, makeGadget, shout } from "./vendor/syncpkg/mod.ts";

// A sync rule's calls return what crosses back, without a Promise: its
// functions (an async one's awaited result), `new`, statics and the
// methods of the handles they return.
const a: string = shout("a");
const b: string = later("b");
const gadget: Gadget = new Gadget("c");
const c: string = gadget.shout();
const d: string = Gadget.make("d").shout();
const e: string = makeGadget("e").label;
console.log(a, b, c, d, e);
