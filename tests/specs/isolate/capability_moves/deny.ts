import { stageAndMove } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// The app denies output/d/x: a folder holding x can't be moved onto d
// through a root either.
const output = await Ende.openRoot("output", { write: true });
await show("move a folder onto a denied path", () => stageAndMove(output));
let x = "missing";
try {
  x = Ende.readTextFileSync("output/d/x");
} catch {
  // not there
}
console.log(`output/d/x: ${x}`);
