// As flipper.ts, and while the real folder is set aside it puts back what
// the main thread's ops took from it (`a/f`, `a/dir/g`), so they keep
// finding something to act on.
self.onmessage = (e: MessageEvent<SharedArrayBuffer>) => {
  const stop = new Int32Array(e.data);
  let flips = 0;
  while (Atomics.load(stop, 0) === 0) {
    move("d/x", "d/hold_real");
    for (const file of ["d/hold_real/a/f", "d/hold_real/a/dir/g"]) {
      try {
        Deno.mkdirSync("d/hold_real/a/dir", { recursive: true });
        Deno.writeTextFileSync(file, "public", { createNew: true });
      } catch {
        // still there
      }
    }
    move("d/hold_link", "d/x");
    move("d/x", "d/hold_link");
    move("d/hold_real", "d/x");
    flips++;
  }
  self.postMessage(flips);
};

// Renames `from` to `to`, which is never there but for one the main
// thread's recursive mkdir made of its own (retried where a path moved,
// it can make one after the folder moved away): that one is cleared away.
// A rename that keeps failing for another reason ends the run.
function move(from: string, to: string) {
  for (let tries = 0;; tries++) {
    try {
      Deno.renameSync(from, to);
      return;
    } catch (e) {
      if (tries === 100) throw e;
      try {
        Deno.removeSync(to, { recursive: true });
      } catch {
        // gone again
      }
    }
  }
}
