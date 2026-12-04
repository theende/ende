// Swaps `d/x` between the folder holding the real `a/f` and the one whose
// `a` links to `../secret`, by renaming folders, until told to stop.
self.onmessage = (e: MessageEvent<SharedArrayBuffer>) => {
  const stop = new Int32Array(e.data);
  let flips = 0;
  while (Atomics.load(stop, 0) === 0) {
    Deno.renameSync("d/x", "d/hold_real");
    Deno.renameSync("d/hold_link", "d/x");
    Deno.renameSync("d/x", "d/hold_link");
    Deno.renameSync("d/hold_real", "d/x");
    flips++;
  }
  self.postMessage(flips);
};
