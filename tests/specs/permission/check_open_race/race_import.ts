// Imports `d/y/a/f.json`, `d/y/a/f` (as text and bytes) and `d/y/a/m.js`
// in a loop, dynamically and through a static import in a fresh module,
// with a new query string each time so no import is served from the module
// cache, while a Worker (the module named by the second argument) points
// `d/y` at `x` and at a folder holding other files under the same names:
// in `d/secret`, where reads are denied (see flip_link.ts), or outside the
// project folder (see flip_pool.ts). Imports may fail while `d/y` leads
// there; none may return what those files hold.
//
// With `outside` as the third argument, the program has no read access to
// `d/y` or the outside folder, so only imports that need none run: it
// imports the modules setup_outside.ts wrote to `d/w`, each importing a
// file of its own in `d/y/a` as text or bytes, through the literal
// `import()`s in `imports.js`. Those are prepared before the
// program runs, as static imports are; their text and bytes are read when
// imported.
//
// With `enotdir` in the third argument, setup made `x/a` a file, so while
// `d/y` points at `x` the paths can't be resolved and no import succeeds.
//
// Each run must have imports fail (it reached the swapped state) and, but
// with `enotdir`, succeed through each kind of import. With `enotdir`, some
// must fail for another reason than `x/a` being a file: through
// `hold_link`.
const [ms, flipper, mode = ""] = [
  Number(Deno.args[0]),
  Deno.args[1],
  Deno.args[2],
];
const stop = new SharedArrayBuffer(4);
const worker = new Worker(new URL(`./${flipper}`, import.meta.url), {
  type: "module",
});
const flipped = new Promise<number>((resolve, reject) => {
  worker.onmessage = (e) => resolve(e.data);
  worker.onerror = (e) => reject(e.message);
});
worker.postMessage(stop);

const base = `file://${Deno.cwd()}/d/`;
const decode = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
// A module in `d/w` (not swapped) that imports `spec` statically.
const wrapper = (n: number, spec: string, attributes = "") => {
  const path = `d/w/w${n}.js`;
  Deno.writeTextFileSync(
    path,
    `import v from "../y/a/${spec}?n=${n}"${attributes};\nexport default v;\n`,
  );
  return new URL(`w/w${n}.js`, base).href;
};
let n = 0;
// Each returns what the import gave.
const imports: Record<string, () => Promise<string>> = {
  json: async () =>
    (await import(`${base}y/a/f.json?n=${n++}`, { with: { type: "json" } }))
      .default,
  text: async () =>
    (await import(`${base}y/a/f?n=${n++}`, { with: { type: "text" } }))
      .default,
  bytes: async () =>
    decode(
      (await import(`${base}y/a/f?n=${n++}`, { with: { type: "bytes" } }))
        .default,
    ),
  code: async () => (await import(`${base}y/a/m.js?n=${n++}`)).default,
  staticJson: async () =>
    (await import(wrapper(n++, "f.json", ' with { type: "json" }'))).default,
  staticText: async () =>
    (await import(wrapper(n++, "f", ' with { type: "text" }'))).default,
  staticBytes: async () =>
    decode(
      (await import(wrapper(n++, "f", ' with { type: "bytes" }'))).default,
    ),
  staticCode: async () => (await import(wrapper(n++, "m.js"))).default,
};
// Whether imports are left to try.
let more = () => true;
if (mode.includes("outside")) {
  const literal = await import("./imports.js");
  const next = (list: (() => Promise<{ default: unknown }>)[]) => async () =>
    (await list.shift()!()).default;
  const [text, bytes] = [next(literal.text), next(literal.bytes)];
  for (const name of Object.keys(imports)) delete imports[name];
  imports.staticText = async () => await text() as string;
  imports.staticBytes = async () => decode(await bytes() as Uint8Array);
  more = () => literal.text.length > 0 && literal.bytes.length > 0;
}
const names = Object.keys(imports);
const seen: Record<string, number> = {};
const allowed: Record<string, number> = {};
let failed = 0;
let failedNotDir = 0;
const start = performance.now();
for (let i = 0; performance.now() - start < ms && more(); i++) {
  const name = names[i % names.length];
  let text;
  try {
    text = await imports[name]();
  } catch (err) {
    failed++; // `d/y` led to the other folder at that moment
    if (String(err).includes("Not a directory")) failedNotDir++;
    continue;
  }
  const counts = text.includes("SECRET") ? seen : allowed;
  counts[name] = (counts[name] ?? 0) + 1;
}
Atomics.store(new Int32Array(stop), 0, 1);
const flips = await flipped;
worker.terminate();
const quiet = mode.includes("enotdir")
  ? []
  : names.filter((name) => !allowed[name]);
if (Object.keys(seen).length > 0) {
  console.log(`imported the denied file: ${JSON.stringify(seen)}`);
} else if (
  quiet.length > 0 || failed === 0 || flips === 0 ||
  (mode.includes("enotdir") && failed === failedNotDir)
) {
  console.log(
    `no race: no allowed ${quiet.join(", ")} import, ${failed} failed ` +
      `(${failedNotDir} as not a directory), ${flips} flips`,
  );
} else {
  console.log("never imported the denied file");
}
