import { add } from "./vendor/plain/mod.ts";

// Without "sync", a call still returns a promise.
const result = add(1, 2);
console.log(result instanceof Promise, await result);
