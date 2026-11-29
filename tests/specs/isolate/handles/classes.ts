import {
  Counter,
  makeCounter,
  makeTally,
  Thenable,
  wrapped,
} from "./vendor/none/classes.ts";

// `new` of an imported class, and its instance's methods, are async.
const counter = await new Counter(1);
console.log(await counter.increment(), await counter.increment(5));
// deno-lint-ignore no-explicit-any
console.log("getter", (counter as any).value);
// Static methods too; an instance they return is a handle as well.
const made = await Counter.create(10);
console.log(await made.increment(), await Counter.created());
const returned = await makeCounter(100);
console.log(await returned.increment(2));
// A method returning `this` gives back a handle to the same object.
console.log(await (await returned.self()).increment());
// A plain object's data is a copy; its methods run on the original.
const tally = await makeTally();
console.log(tally.label, await tally.add(2), await tally.add(3), tally.count);
// A class can't be called without `new`.
try {
  // deno-lint-ignore no-explicit-any
  (Counter as any)(1);
} catch (e) {
  console.log((e as Error).message);
}
// A method's error keeps its class.
try {
  await counter.fail();
} catch (e) {
  console.log((e as Error).name, (e as Error).message, e instanceof RangeError);
}
// `then` is never proxied: a handle isn't a thenable, and `new` gives the
// instance, never what its `then` resolves to.
const instance = await new Thenable();
// deno-lint-ignore no-explicit-any
console.log(typeof (instance as any).then, await instance.ping());
const { thenable } = await wrapped();
console.log(
  // deno-lint-ignore no-explicit-any
  typeof (thenable as any).then,
  (await thenable) === thenable,
  await thenable.ping(),
);
