// Points `d/y` at `../outside` and back at `x` in turn by renaming the links
// setup_outside.ts made in `d/pool` over it, each rename replacing it whole,
// until told to stop or out of links. Renaming a link needs read access to
// `d/pool` only, not to where the links lead.
self.onmessage = (e: MessageEvent<SharedArrayBuffer>) => {
  const stop = new Int32Array(e.data);
  let flips = 0;
  try {
    while (Atomics.load(stop, 0) === 0) {
      Deno.renameSync(`d/pool/out${flips}`, "d/y");
      Deno.renameSync(`d/pool/in${flips}`, "d/y");
      flips++;
    }
  } catch (err) {
    if (!(err instanceof Deno.errors.NotFound)) throw err;
  }
  self.postMessage(flips);
};
