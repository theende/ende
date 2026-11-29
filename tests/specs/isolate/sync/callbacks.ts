import {
  add,
  callNow,
  echo,
  keep,
  keptResult,
  poke,
} from "./vendor/sync/mod.ts";

// A callback the sandbox calls while the app waits for a sync call fails
// in the sandbox, and the sync call still returns.
console.log(callNow(() => "from the app"));
// Called after the sync call returned, the same kind of callback works.
let ran!: (value: string) => void;
const done = new Promise<string>((resolve) => (ran = resolve));
console.log(keep(() => {
  ran("the app's callback ran");
  // A sync call from it works: the sandbox isn't waiting for the app.
  return `from the app, later, ${add(1, 2)}`;
}));
console.log(await done);
await new Promise((resolve) => setTimeout(resolve, 0));
console.log(keptResult());
// Messages still come the usual way after a sync call made while the
// worker's messages were already awaited (here, from a later task).
let ranAgain!: (value: string) => void;
const again = new Promise<string>((resolve) => (ranAgain = resolve));
console.log(keep(() => {
  ranAgain("the app's callback ran again");
  return "again";
}));
console.log(await again);
// The app's own function, sent back by the sandbox, is a handle to the
// sandbox's stand-in, so calling it calls back into the app during the
// sync call: refused.
const back = echo(() => "round trip");
try {
  back();
} catch (e) {
  console.log((e as Error).message);
}
// A call with an id that isn't a number, while the app waits, is ignored:
// the sync call returns what the sandbox returned.
console.log(poke());
