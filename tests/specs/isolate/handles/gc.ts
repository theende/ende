import { drop, freedHere, keep, make } from "./vendor/none/gc.ts";

declare const gc: () => void;
const tick = () => new Promise((resolve) => setTimeout(resolve, 10));

// Once the app's stand-in is collected, the sandbox frees the object.
let handle: { ping(): Promise<string> } | undefined = await make();
console.log(await handle.ping());
handle = undefined;
let freedInSandbox = 0;
for (let i = 0; i < 100 && freedInSandbox === 0; i++) {
  gc();
  await tick();
  freedInSandbox = await freedHere();
}
console.log("freed in the sandbox:", freedInSandbox);

// And the other way: a callback the app passes is freed once the sandbox
// lets go of it.
let freedInApp = 0;
const registry = new FinalizationRegistry(() => {
  freedInApp++;
});
await (() => {
  const callback = () => "called";
  registry.register(callback, undefined);
  return keep(callback);
})();
await drop();
for (let i = 0; i < 100 && freedInApp === 0; i++) {
  gc();
  await tick();
}
console.log("freed in the app:", freedInApp);
