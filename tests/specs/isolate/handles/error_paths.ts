// deno-lint-ignore-file no-explicit-any
import { catchFrom, fail, inspect } from "./vendor/none/errors.ts";

// Going down into a sandbox, an error keeps only its name, message and
// cause (the same, recursively): not its stack or other properties.
console.log(
  await catchFrom(() => {
    const error: any = new RangeError("app failed", {
      cause: new TypeError("the cause"),
    });
    error.secret = "app data";
    throw error;
  }),
);
console.log(await inspect(new SyntaxError("as data")));
// Going up, a sandbox's error keeps its stack.
try {
  await fail();
} catch (e) {
  console.log(
    (e as Error).message,
    String((e as Error).stack).includes("vendor/none/errors.ts"),
  );
}
