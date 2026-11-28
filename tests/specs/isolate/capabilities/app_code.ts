import { move, read, write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// A write root over the app's own folder isn't passed into a sandbox at all
// (rule B, as for a write grant): it could rewrite another entry point the
// next run starts, an app module, or move a folder of config into place.
const here = await Ende.openRoot(".", { write: true });
await show(
  "other entry point",
  () => write(here, "scripts/deploy.ts", "console.log('rewritten');"),
);
await show("app module", () => write(here, "show.ts", "// rewritten"));
await show("rename", () => move(here, "output", "packages"));
console.log(`scripts/deploy.ts: ${Ende.readTextFileSync("scripts/deploy.ts")}`);
// A read-only root over the project still crosses.
await show(
  "read-only root",
  async () => read(await Ende.openRoot("."), "scripts/deploy.ts"),
);
