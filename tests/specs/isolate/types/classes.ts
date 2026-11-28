import { Gadget, makeGadget } from "./vendor/pkg/widgets.ts";

// A class is a constructor whose `new` resolves to its instance's handle,
// whose methods are async; so are its statics and the instances a function
// returns. The class's type is its instances' handles.
const gadget: Gadget = await new Gadget("a");
const shouted: string = await gadget.shout();
const made = await Gadget.make("b");
const label: string = made.label;
const other = await makeGadget("c");
const loud: string = await other.shout();
console.log(shouted, label, loud);
