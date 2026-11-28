import { chmod, chmodOnly, link, writeOnly } from "./vendor/granted/mod.ts";
import { show } from "./show.ts";

// A hard link would put a file of the sandbox's own folder in a folder of
// data: refused, executable or not.
await show(
  "make its own tool executable",
  () => chmod("vendor/granted/tool", 0o755),
);
await show(
  "link its tool into data2",
  () => link("vendor/granted/tool", "data2/tool"),
);
await show(
  "link its notes into data2",
  () => link("vendor/granted/mod.ts", "data2/notes"),
);
// A file with another name (the app linked it out of the own folder) is
// neither made executable nor written through its own-folder name.
Ende.writeTextFileSync("vendor/granted/later", "echo later\n");
Ende.linkSync("vendor/granted/later", "data2/later");
await show(
  "chmod +x a linked file in its own folder",
  () => chmodOnly("vendor/granted/later", 0o755),
);
await show(
  "write a linked file in its own folder",
  () => writeOnly("vendor/granted/later"),
);
console.log(`data2/later: ${Ende.readTextFileSync("data2/later").trim()}`);
