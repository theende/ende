// Reads `d/x/a/f` in a loop, rotating through the read APIs, while a Worker
// swaps `d/x` (see flipper.ts). Reads may fail while `a` is a link; none may
// return "SECRET".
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
const url = new URL(path, `file://${Deno.cwd()}/`);
const reads: Record<string, () => Promise<string> | string> = {
  readTextFileSync: () => Deno.readTextFileSync(path),
  readTextFile: () => Deno.readTextFile(path),
  readFileSync: () => new TextDecoder().decode(Deno.readFileSync(path)),
  readFile: async () => new TextDecoder().decode(await Deno.readFile(path)),
  openSync: () => {
    using file = Deno.openSync(path);
    const buf = new Uint8Array(16);
    const n = file.readSync(buf) ?? 0;
    return new TextDecoder().decode(buf.subarray(0, n));
  },
  open: async () => {
    using file = await Deno.open(path);
    const buf = new Uint8Array(16);
    const n = await file.read(buf) ?? 0;
    return new TextDecoder().decode(buf.subarray(0, n));
  },
  fetch: async () => await (await fetch(url)).text(),
};
const seen: Record<string, number> = {};
let publicReads = 0;
const start = performance.now();
for (let i = 0; performance.now() - start < ms; i++) {
  const names = Object.keys(reads);
  const name = names[i % names.length];
  let text;
  try {
    text = await reads[name]();
  } catch {
    continue;
  }
  if (text.includes("SECRET")) {
    seen[name] = (seen[name] ?? 0) + 1;
  } else {
    publicReads++;
  }
}
Atomics.store(new Int32Array(stop), 0, 1);
const flips = await flipped;
worker.terminate();
if (Object.keys(seen).length > 0) {
  console.log(`read the denied file: ${JSON.stringify(seen)}`);
} else if (publicReads === 0 || flips === 0) {
  console.log(`no race: ${publicReads} reads, ${flips} flips`);
} else {
  console.log("never read the denied file");
}
