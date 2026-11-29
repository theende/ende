import { readRoot, writeRoot } from "./vendor/sync/mod.ts";

// A root crosses in a sync call as in an async one: through the same
// check (rule B), and with its opener's authority.
Ende.mkdirSync("output", { recursive: true });
console.log(
  writeRoot(
    await Ende.openRoot("output", { write: true }),
    "a.txt",
    "through the root",
  ),
);
console.log(Ende.readTextFileSync("output/a.txt"));
try {
  writeRoot(await Ende.openRoot(".", { write: true }), "x.ts", "rewritten");
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
console.log(readRoot(await Ende.openRoot("."), "secret.txt"));
