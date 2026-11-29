import { inside, readData } from "./vendor/a/b/mod.ts";

// The inner rule holds its linked folder, imported directly...
console.log("app -> b:", await readData());
console.log("b -> b:", await inside());
