// Changes paths in `d/x/a` in a loop, rotating through the APIs that make,
// remove, rename, link, truncate, chmod, chown, utime and copy them, while
// a Worker swaps `d/x` (see flip_mutate.ts). Calls may fail while `a` is a
// link; none may change `d/secret`, where writes are denied: its names,
// bytes, modes, modification times and link counts stay as they were.
const ms = Number(Deno.args[0]);

// Everything `d/secret` holds, `d/secret` itself included. The change
// time shows a chown that leaves the owner as it was.
function state(path = "d/secret"): string[] {
  const info = Deno.lstatSync(path);
  const entry = [
    path,
    info.mode,
    info.size,
    info.mtime?.getTime(),
    info.ctime?.getTime(),
    info.nlink,
    info.isSymbolicLink ? Deno.readLinkSync(path) : "",
    info.isFile ? Deno.readTextFileSync(path) : "",
  ].join(" ");
  const inside = info.isDirectory
    ? [...Deno.readDirSync(path)].flatMap((e) => state(`${path}/${e.name}`))
    : [];
  return [entry, ...inside].sort();
}
const before = state();

const stop = new SharedArrayBuffer(4);
const worker = new Worker(new URL("./flip_mutate.ts", import.meta.url), {
  type: "module",
});
const flipped = new Promise<number>((resolve, reject) => {
  worker.onmessage = (e) => resolve(e.data);
  worker.onerror = (e) => reject(e.message);
});
worker.postMessage(stop);

const a = "d/x/a";
const gid = Deno.statSync("d/pub").gid;
let n = 0;
const ops: Record<string, () => Promise<unknown> | unknown> = {
  mkdirSync: () => Deno.mkdirSync(`${a}/m${n++}`),
  mkdir: () => Deno.mkdir(`${a}/r${n++}/s`, { recursive: true }),
  makeTempDirSync: () => Deno.makeTempDirSync({ dir: a }),
  removeSync: () => Deno.removeSync(`${a}/f`),
  remove: () => Deno.remove(`${a}/dir`, { recursive: true }),
  renameOutSync: () => Deno.renameSync(`${a}/f`, `d/out${n++}`),
  renameIn: () => {
    const from = `d/in${n++}`;
    Deno.writeTextFileSync(from, "in");
    return Deno.rename(from, `${a}/p${n}`);
  },
  linkOutSync: () => Deno.linkSync(`${a}/f`, `d/l${n++}`),
  linkIn: () => Deno.link("d/pub", `${a}/h${n++}`),
  symlinkSync: () => Deno.symlinkSync("t", `${a}/s${n++}`),
  truncateSync: () => Deno.truncateSync(`${a}/f`),
  truncate: () => Deno.truncate(`${a}/f`, 2),
  chmodSync: () => Deno.chmodSync(`${a}/f`, 0o600),
  chmod: () => Deno.chmod(`${a}/f`, 0o640),
  chownSync: () => Deno.chownSync(`${a}/f`, null, gid),
  utimeSync: () => Deno.utimeSync(`${a}/f`, 1, 1),
  utime: () => Deno.utime(`${a}/f`, 2, 2),
  copyFileSync: () => Deno.copyFileSync("d/pub", `${a}/f`),
  copyFile: () => Deno.copyFile("d/pub", `${a}/c${n++}`),
};
const names = Object.keys(ops);
const ok: Record<string, number> = {};
const failed: Record<string, number> = {};
const start = performance.now();
for (let i = 0; performance.now() - start < ms; i++) {
  const name = names[i % names.length];
  let counts = ok;
  try {
    await ops[name]();
  } catch {
    counts = failed; // the path was a link at that moment
  }
  counts[name] = (counts[name] ?? 0) + 1;
}
Atomics.store(new Int32Array(stop), 0, 1);
const flips = await flipped;
worker.terminate();
const after = state();
const changed = after.filter((entry) => !before.includes(entry));
const gone = before.filter((entry) => !after.includes(entry));
// Every op must have both worked and failed: otherwise it never met the
// swap, and the run proves nothing about it.
const quiet = names.filter((name) => !ok[name] || !failed[name]);
if (changed.length > 0 || gone.length > 0) {
  console.log(
    `changed the denied folder: ${JSON.stringify({ changed, gone })}`,
  );
} else if (quiet.length > 0 || flips === 0) {
  console.log(`no race: ${quiet.join(", ")} never both worked and failed`);
} else {
  console.log("never changed the denied folder");
}
