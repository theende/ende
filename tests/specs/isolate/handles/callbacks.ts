import { reader, readThrough, readWith } from "./vendor/none/callbacks.ts";
import { reader as dataReader } from "./vendor/data/mod.ts";

// A callback the app passes runs in the app, with the app's permissions (a
// capability the app hands over); the sandbox's own read is still denied.
console.log(await readThrough((path) => Ende.readTextFileSync(path)));
console.log(await readWith({ read: (path) => Ende.readTextFile(path) }));

// A function a sandbox returns runs in the sandbox, with the sandbox's
// permissions, even when the app calls it.
const read = await reader();
try {
  await read("secret.txt");
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
const readData = await dataReader();
console.log((await readData("data/a.txt")).trim());
try {
  await readData("secret.txt");
} catch (e) {
  console.log((e as Error).name);
}
