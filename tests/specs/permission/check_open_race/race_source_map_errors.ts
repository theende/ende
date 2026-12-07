// Starts Workers in a loop, each throwing an error whose source map names
// files under `d/x/a` (see race_source_map.ts), while a Worker swaps `d/x`
// (see flipper.ts). Their errors are printed on stderr; the program goes on.
const ms = Number(Deno.args[0]);
const stop = new SharedArrayBuffer(4);
const flipper = new Worker(new URL("./flipper.ts", import.meta.url), {
  type: "module",
});
const flipped = new Promise<number>((resolve, reject) => {
  flipper.onmessage = (e) => resolve(e.data);
  flipper.onerror = (e) => reject(e.message);
});
flipper.postMessage(stop);

const base = `file://${Deno.cwd()}/d/x/a/`;
const inlineMap = btoa(
  JSON.stringify({
    version: 3,
    sources: [`${base}f`],
    names: [],
    mappings: "AAAA",
  }),
);
const blob = (mapUrl: string) =>
  URL.createObjectURL(
    new Blob([`throw new Error("boom");\n//# sourceMappingURL=${mapUrl}\n`], {
      type: "text/javascript",
    }),
  );
const workers = [
  blob(`data:application/json;base64,${inlineMap}`),
  blob(`${base}m.map`),
];
const counts = [0, 0];
const start = performance.now();
for (let i = 0; performance.now() - start < ms; i++) {
  await new Promise<void>((resolve) => {
    const worker = new Worker(workers[i % 2], { type: "module" });
    worker.onerror = (e) => {
      e.preventDefault();
      worker.terminate();
      resolve();
    };
  });
  counts[i % 2]++;
}
Atomics.store(new Int32Array(stop), 0, 1);
const flips = await flipped;
flipper.terminate();
console.log(JSON.stringify({ inline: counts[0], external: counts[1], flips }));
