import {
  add,
  adder,
  Counter,
  echo,
  fail,
  later,
  read,
} from "./vendor/sync/mod.ts";

// A sync rule's calls return values, not promises.
const sum = add(1, 2);
console.log(sum, sum instanceof Promise);
// An async function's result is awaited in the sandbox.
console.log(later("awaited there"));
// `new`, an instance's methods and a static are sync too.
const counter = new Counter(1);
console.log(counter.increment(), counter.increment(5));
const made = Counter.create(10);
console.log(made.increment());
// So are the functions a call returns.
console.log(adder(10)(5));
// Errors are thrown at the call, with their class, message and stack.
try {
  fail();
} catch (e) {
  console.log(
    e instanceof TypeError,
    (e as Error).message,
    (e as Error).stack!.includes("vendor/sync/mod.ts"),
  );
}
try {
  counter.fail();
} catch (e) {
  console.log(e instanceof RangeError, (e as Error).message);
}
// What can't go down is refused at the call, as in an async one.
try {
  echo(Ende);
} catch (e) {
  console.log((e as Error).message);
}
// The sandbox keeps its own permissions: ./data, nothing else, even with
// --allow-read.
console.log(read("data/a.txt"));
try {
  read("secret.txt");
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
