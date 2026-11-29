// deno-lint-ignore-file no-explicit-any
import { answer, badIds, shapes, unsolicited } from "./vendor/none/review.ts";
import { pokeInner } from "./vendor/outer/mod.ts";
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
// Nor a call whose id isn't a number (a transferred port can't even be
// echoed back): it is ignored.
console.log(await badIds());
// The same from a nested sandbox into its outer one leaves the outer's
// worker running.
console.log(await pokeInner());
await new Promise((resolve) => setTimeout(resolve, 100));
console.log("app alive:", await keep(1));
