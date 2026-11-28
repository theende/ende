import { read, write } from "./vendor/none/mod.ts";
import { writeData } from "./vendor/data_writer/mod.ts";
import { writeOwn } from "./vendor/own/mod.ts";
import { show } from "./show.ts";

// A write root on a folder holding code (here an entry point a later run
// starts) isn't passed into a sandbox; a read-only one is.
await show(
  "write root on scripts",
  async () =>
    write(await Ende.openRoot("scripts", { write: true }), "deploy.ts"),
);
console.log(
  `scripts/deploy.ts: ${Ende.readTextFileSync("scripts/deploy.ts").trim()}`,
);
await show(
  "read-only root on scripts",
  async () => read(await Ende.openRoot("scripts"), "deploy.ts"),
);
// A folder of data still takes a write root, or a write grant.
await show(
  "write root on data",
  async () => write(await Ende.openRoot("data", { write: true }), "note.txt"),
);
await show("write grant on data", () => writeData());
// A sandbox still writes its own folder, code and all.
await show("write grant on its own folder", () => writeOwn());
