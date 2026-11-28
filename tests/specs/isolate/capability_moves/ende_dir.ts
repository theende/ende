import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// A write root holding the module cache (here a project-local ENDE_DIR)
// isn't passed into a sandbox; one beside it is.
await show(
  "root holding ENDE_DIR",
  async () => write(await Ende.openRoot("area", { write: true }), "note.txt"),
);
await show(
  "root beside it",
  async () =>
    write(await Ende.openRoot("area/stage", { write: true }), "note.txt"),
);
