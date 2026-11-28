import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// The app's deny rule applies through the root it passes.
const output = await Ende.openRoot("output", { write: true });
await show("allowed", () => write(output, "y", "y"));
await show("denied", () => write(output, "x", "x"));
