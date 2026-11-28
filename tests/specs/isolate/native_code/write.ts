import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// Native libraries are code too: a sandbox writes none outside its own
// folder, by any of their names.
for (
  const name of [
    "libx.dylib",
    "libx.so",
    "libx.so.1.2",
    "x.DLL",
    "addon.node",
    "x.txt",
  ]
) {
  await show(name, () => write(name));
}
