import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// Code a sandbox writes through a root never loads in the app.
const output = await Ende.openRoot("output", { write: true });
await show("write", () => write(output, "evil.ts", "console.log('ran');"));
await show("import", () => import("./output/evil.ts"));
