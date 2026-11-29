// deno-lint-ignore-file no-explicit-any
import { arm, Widget } from "./vendor/sync/forge.ts";
import {
  arm as armAsync,
  Widget as AsyncWidget,
} from "./vendor/plain/forge.ts";

// `new` answered with a value that isn't an object is an invalid message,
// sync or async, never an empty stand-in or the bare value.
console.log(new Widget().hi());
console.log(arm());
try {
  const widget: any = new Widget();
  console.log("sync accepted:", typeof widget, Object.keys(widget));
} catch (e) {
  console.log("sync:", (e as Error).message);
}
console.log(await armAsync());
try {
  console.log("async accepted:", await new AsyncWidget());
} catch (e) {
  console.log("async:", (e as Error).message);
}
