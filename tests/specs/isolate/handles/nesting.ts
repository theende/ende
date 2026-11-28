// deno-lint-ignore-file no-explicit-any
import {
  Box,
  delegate,
  innerReader,
  passFile,
  relay,
} from "./vendor/outer/mod.ts";

// The app's callback, passed on by the outer sandbox, runs in the app.
console.log(await relay(() => Ende.readTextFile("secret.txt")));
// The inner sandbox's object, returned through the outer one, reads with
// the inner sandbox's permissions.
const reader = await innerReader();
try {
  await (reader as any).read("data/a.txt");
} catch (e) {
  console.log("inner reader:", (e as Error).name);
}
// What the outer sandbox hands the inner one runs with the outer's grant,
// and doesn't lead to the outer's globals.
console.log(await delegate());
// A class the outer sandbox passes on from the inner one is still a class.
const box = await new Box("gift");
console.log(box.content, await box.open());
// Into the inner sandbox, too, only the outer one's own code crosses.
console.log(await passFile());
