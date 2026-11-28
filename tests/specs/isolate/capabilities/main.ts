import {
  openOwn,
  read,
  viaSubRoot,
  write,
  writePlain,
} from "./vendor/none/mod.ts";
import { show } from "./show.ts";

const output = await Ende.openRoot("output", { write: true });
// A sandbox granted nothing writes and reads through a root with the
// authority the app opened it with, sub-roots included...
await show("write", () => write(output, "a.txt", "hello"));
console.log(`app reads: ${Ende.readTextFileSync("output/a.txt")}`);
await show("read", () => read(output, "a.txt"));
await show("sub-root", () => viaSubRoot(output, "sub", "b.txt"));
console.log(`app reads: ${Ende.readTextFileSync("output/sub/b.txt")}`);
// ...and can't get out of it.
await show("up", () => write(output, "../escaped.txt", "x"));
await show("absolute", () => write(output, `${Ende.cwd()}/escaped.txt`, "x"));
let escaped = true;
try {
  Ende.statSync("escaped.txt");
} catch {
  escaped = false;
}
console.log(`escaped: ${escaped}`);
// Without the root, the same folder is out of its reach.
await show("plain path", () => writePlain("output/c.txt"));
await show("own root", () => openOwn("output"));
// What no sandbox may write stays refused through a root too.
await show("config name", () => write(output, "ende.json", "{}"));
