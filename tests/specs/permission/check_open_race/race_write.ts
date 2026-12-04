// Writes to and creates files in `d/x/a` in a loop, rotating through the
// write APIs, while a Worker swaps `d/x` (see flipper.ts). Writes may fail
// while `a` is a link; none may change `d/secret/f` or create a file in
// `d/secret`, where writes are denied.
const ms = Number(Deno.args[0]);
const stop = new SharedArrayBuffer(4);
const worker = new Worker(new URL("./flipper.ts", import.meta.url), {
  type: "module",
});
const flipped = new Promise<number>((resolve, reject) => {
  worker.onmessage = (e) => resolve(e.data);
  worker.onerror = (e) => reject(e.message);
});
worker.postMessage(stop);

const path = "d/x/a/f";
const data = new TextEncoder().encode("written");
let n = 0;
const writes: Record<string, () => Promise<unknown> | unknown> = {
  writeTextFileSync: () => Deno.writeTextFileSync(path, "written"),
  writeTextFile: () => Deno.writeTextFile(path, "written"),
  writeFileSync: () => Deno.writeFileSync(path, data),
  writeFile: () => Deno.writeFile(path, data),
  appendSync: () => Deno.writeTextFileSync(path, "!", { append: true }),
  openTruncateSync: () =>
    Deno.openSync(path, { write: true, truncate: true }).close(),
  openTruncate: async () =>
    (await Deno.open(path, { write: true, truncate: true })).close(),
  openCreateSync: () =>
    Deno.openSync(`d/x/a/c${n++}`, { write: true, create: true }).close(),
  openCreateNew: async () =>
    (await Deno.open(`d/x/a/c${n++}`, { write: true, createNew: true }))
      .close(),
  writeCreate: () => Deno.writeTextFileSync(`d/x/a/w${n++}`, "new"),
  makeTempFileSync: () => Deno.makeTempFileSync({ dir: "d/x/a" }),
  makeTempFile: () => Deno.makeTempFile({ dir: "d/x/a" }),
};
let done = 0;
const start = performance.now();
for (let i = 0; performance.now() - start < ms; i++) {
  const names = Object.keys(writes);
  try {
    await writes[names[i % names.length]]();
    done++;
  } catch {
    // the path was a link at that moment
  }
}
Atomics.store(new Int32Array(stop), 0, 1);
const flips = await flipped;
worker.terminate();
const secret = Deno.readTextFileSync("d/secret/f");
const created = [...Deno.readDirSync("d/secret")]
  .map((entry) => entry.name)
  .filter((name) => name !== "f");
if (secret !== "SECRET" || created.length > 0) {
  const f = JSON.stringify(secret);
  console.log(
    `wrote the denied folder: f is ${f}, ${created.length} files created`,
  );
} else if (done === 0 || flips === 0) {
  console.log(`no race: ${done} writes, ${flips} flips`);
} else {
  console.log("never wrote the denied folder");
}
