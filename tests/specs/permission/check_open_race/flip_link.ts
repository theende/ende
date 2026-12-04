// Points the symlink `d/y` at `x` (the folder holding the real `a/f.json`)
// and at `hold_link` (whose `a` links to `../secret`) in turn, replacing it
// in a single rename each time, until told to stop.
self.onmessage = (e: MessageEvent<SharedArrayBuffer>) => {
  const stop = new Int32Array(e.data);
  let flips = 0;
  while (Atomics.load(stop, 0) === 0) {
    for (const target of ["hold_link", "x"]) {
      Deno.symlinkSync(target, "d/y_next");
      Deno.renameSync("d/y_next", "d/y");
    }
    flips++;
  }
  self.postMessage(flips);
};
