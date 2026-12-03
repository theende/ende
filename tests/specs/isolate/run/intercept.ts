import { intercepted } from "./intercept_plant.ts";
import greet from "./vendor/none/mod.ts";

console.log(await greet("app"));
console.log("intercepted:", JSON.stringify(intercepted));
