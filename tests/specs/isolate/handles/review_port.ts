import { keep, port } from "./vendor/none/review.ts";

// No MessagePort crosses either way (only `Ende.Root`s are transferred), so
// a write root can't reach a sandbox over a port that skips the worker's
// own message path, where rule B is checked.
try {
  console.log(await port());
} catch (e) {
  console.log("up:", (e as Error).name);
}
const { port1 } = new MessageChannel();
try {
  console.log(await keep(port1));
} catch (e) {
  console.log("down:", (e as Error).name);
}
port1.close();
