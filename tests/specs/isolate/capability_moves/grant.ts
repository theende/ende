import { move } from "./vendor/granted/mod.ts";
import { exists } from "./exists.ts";
import { show } from "./show.ts";

// A folder holding a config file can't be moved where Ende would read it
// (here, a workspace member), with a write grant...
await show(
  "move a folder holding ende.json",
  () => move("vendor/granted/payload", "packages/evil"),
);
console.log(`packages/evil: ${exists("packages/evil")}`);
// ...while other folders still move.
await show(
  "move a plain folder",
  () => move("vendor/granted/plain", "packages/moved"),
);
