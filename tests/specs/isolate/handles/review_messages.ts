// deno-lint-ignore-file no-explicit-any
import { answer, shapes, unsolicited } from "./vendor/none/review.ts";
import { keep } from "./vendor/none/review.ts";

// A malformed reply rejects the call it answers, with an error; nothing a
// sandbox posts throws out of the app's message handler.
for (let shape = 0; shape < shapes; shape++) {
  try {
    console.log(shape, "resolved:", await answer(shape));
  } catch (e: any) {
    console.log(
      shape,
      "rejected:",
      e instanceof Error ? `${e.name}: ${e.message}` : String(e),
    );
  }
}
console.log(await unsolicited());
await new Promise((resolve) => setTimeout(resolve, 100));
console.log("app alive:", await keep(1));
