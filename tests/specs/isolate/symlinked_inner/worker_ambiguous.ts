// An app worker whose main module is the ambiguous one.
const worker = new Worker(new URL("./vendor/x/m/mod.ts", import.meta.url), {
  type: "module",
});
worker.onerror = (event) => {
  console.log("worker error:", event.message);
  event.preventDefault();
  worker.terminate();
};
