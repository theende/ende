import { ownBlob, plugin, revoke } from "./vendor/none/review.ts";

// Code a sandbox puts in a blob: URL never loads in the app.
const url = await plugin();
try {
  console.log((await import(url)).run());
} catch (e) {
  console.log("refused:", (e as Error).message);
}
// Nor in a worker the app starts from it.
console.log(
  await new Promise((resolve) => {
    let worker: Worker;
    try {
      worker = new Worker(url, { type: "module" });
    } catch (e) {
      return resolve(`worker refused: ${(e as Error).message}`);
    }
    worker.onerror = (event) => {
      event.preventDefault();
      resolve(`worker refused: ${event.message}`);
    };
    worker.onmessage = () => resolve("worker ran");
  }),
);
// A sandbox may load its own blob, but not revoke the app's.
console.log(await ownBlob());
const mine = URL.createObjectURL(
  new Blob(["export const x = 'the app still has its blob'"], {
    type: "text/javascript",
  }),
);
console.log(await revoke(mine));
console.log((await import(mine)).x);
