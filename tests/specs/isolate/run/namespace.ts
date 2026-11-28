import * as greeting from "./vendor/none/greet.ts";
import { greet } from "./vendor/none/greet.ts";

// What can cross (a class too), and the same function a named import
// gets.
console.log(Object.keys(greeting).join(","), greeting.greet === greet);
console.log(await greeting.greet("namespace"));
const { extra } = await import("./vendor/none/extra.ts");
console.log(await extra());
const dynamic = await import("./vendor/none/greet.ts");
console.log(Object.keys(dynamic).join(","), dynamic.greet === greet);
// `withGetter` holds a getter, which shows only when the sandbox runs.
try {
  await import("./vendor/none/mod.ts");
} catch (e) {
  console.log((e as Error).message);
}
