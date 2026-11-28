import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// A file starting with #! is a script, whatever its name: a folder holding
// one isn't a folder of data.
await show(
  "write root on tools",
  async () => write(await Ende.openRoot("tools", { write: true }), "note.txt"),
);
