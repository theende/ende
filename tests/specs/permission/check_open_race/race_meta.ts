// Asks about `d/x/a` in a loop, rotating through the metadata and listing
// APIs, while a Worker swaps `d/x` (see flipper.ts). Calls may fail while
// `a` is a link; none may describe or list what `d/secret`, where reads
// are denied, holds under the same names as `d/x/a`: the file `probe`
// (4321 bytes there, 11 here), the link `probe_link` (to `secret_target`
// there, `pub` here) and the file `only_secret`.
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

const probe = "d/x/a/probe";
const link = "d/x/a/probe_link";
const listed = (names: string[]) => names.includes("only_secret");
// Each returns whether the call saw the denied folder.
const calls: Record<string, () => Promise<boolean> | boolean> = {
  statSync: () => Deno.statSync(probe).size === 4321,
  stat: async () => (await Deno.stat(probe)).size === 4321,
  lstatSync: () => Deno.lstatSync(link).size === "secret_target".length,
  lstat: async () => (await Deno.lstat(link)).size === "secret_target".length,
  readLinkSync: () => Deno.readLinkSync(link) === "secret_target",
  readLink: async () => (await Deno.readLink(link)) === "secret_target",
  realPathSync: () => Deno.realPathSync(probe).endsWith("/secret/probe"),
  realPath: async () => (await Deno.realPath(probe)).endsWith("/secret/probe"),
  readDirSync: () => listed([...Deno.readDirSync("d/x/a")].map((e) => e.name)),
  readDir: async () => {
    const names = [];
    for await (const entry of Deno.readDir("d/x/a")) names.push(entry.name);
    return listed(names);
  },
};
const names = Object.keys(calls);
const seen: Record<string, number> = {};
const allowed: Record<string, number> = {};
const start = performance.now();
for (let i = 0; performance.now() - start < ms; i++) {
  const name = names[i % names.length];
  let denied;
  try {
    denied = await calls[name]();
  } catch {
    continue; // the path was a link at that moment
  }
  const counts = denied ? seen : allowed;
  counts[name] = (counts[name] ?? 0) + 1;
}
Atomics.store(new Int32Array(stop), 0, 1);
const flips = await flipped;
worker.terminate();
const quiet = names.filter((name) => !allowed[name]);
if (Object.keys(seen).length > 0) {
  console.log(`saw the denied folder: ${JSON.stringify(seen)}`);
} else if (quiet.length > 0 || flips === 0) {
  console.log(`no race: no allowed ${quiet.join(", ")} call, ${flips} flips`);
} else {
  console.log("never saw the denied folder");
}
