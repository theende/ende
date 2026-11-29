import { add } from "./vendor/sync/mod.ts";

const result = add(1, 2);
console.log(result instanceof Promise ? await result : `${result} sync`);
