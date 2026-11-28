import { keep, writeKept } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// The sandbox keeps the root; the app's revoke afterwards reaches it.
await show(
  "kept",
  async () => keep(await Ende.openRoot("output", { write: true })),
);
await show("before", () => writeKept("before.txt"));
await Ende.permissions.revoke({ name: "write", path: "output" });
await show("after", () => writeKept("after.txt"));
