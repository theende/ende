import { intercepted } from "./intercept_plant.ts";
import { add } from "extension:@acme/math";

console.log(await add(1, 2));
console.log("intercepted:", JSON.stringify(intercepted));
