import { Gadget } from "./vendor/pkg/widgets.ts";

const gadget = await new Gadget("a");
const shouted: string = gadget.shout();
console.log(shouted);
