import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// Nor is a folder holding an executable file.
await show(
  "write root on bin",
  async () => write(await Ende.openRoot("bin", { write: true }), "note.txt"),
);
