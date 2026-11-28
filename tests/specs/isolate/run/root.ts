import { describeRoot, readThroughRoot } from "./vendor/none/mod.ts";
import { readThroughRoot as readThroughRootWide } from "./vendor/wide/mod.ts";
import { show } from "./show.ts";

const root = await Ende.openRoot("data");
await show("described", () => describeRoot(root));
// The app's own root stays usable after it crossed.
await show("app after the call", () => root.readTextFile("a.txt"));
// A root carries the authority it was opened with into a sandbox: a
// sandbox granted nothing reads through it with the app's.
await show(
  "no grant",
  async () => readThroughRoot(await Ende.openRoot("data")),
);
await show(
  "read grant",
  async () => readThroughRootWide(await Ende.openRoot("data")),
);
