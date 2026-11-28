import { move } from "./vendor/none/mod.ts";
import { exists } from "./exists.ts";
import { show } from "./show.ts";

// Through a write root: one over a staged folder of config holds code (a
// config file is JSON), so it isn't passed at all...
await show("root over a staged config folder", async () =>
  move(
    await Ende.openRoot("staging", { write: true }),
    "payload",
    "evil",
  ));
// ...and in a folder of data, a folder holding a lockfile name doesn't move,
// while other folders still do.
const drop = await Ende.openRoot("drop", { write: true });
await show(
  "move a folder holding ende.lock",
  () => move(drop, "stage", "moved"),
);
console.log(`drop/moved: ${exists("drop/moved")}`);
await show("move a plain folder", () => move(drop, "plain", "moved"));
