import { create, rename, write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// Through a write root on a folder of data, a sandbox writes data but no
// file Ende could load as code, whatever the case or the route.
const data = await Ende.openRoot("data", { write: true });
await show("write x.txt", () => write(data, "x.txt"));
await show("write x.js", () => write(data, "x.js"));
await show("write X.JS", () => write(data, "X.JS"));
await show("write x.json", () => write(data, "x.json"));
await show("rename x.txt to x.js", () => rename(data, "x.txt", "x.js"));
await show("open y.mjs to create it", () => create(data, "y.mjs"));
