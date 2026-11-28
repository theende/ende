// deno-lint-ignore-file no-explicit-any
import { fromHelper } from "./review_helper.js";
import { keep } from "./vendor/none/review.ts";

// Only functions defined in a module the app loaded are its own code:
// `eval` and `new Function` don't count, whatever `sourceURL` they claim.
const cases: Record<string, any> = {
  arrow: () => 1,
  helper: fromHelper,
  dataModule: (await import("data:text/javascript,export const f = () => 1")).f,
  newFunction: new Function("return 1"),
  newFunctionSourceURL: new Function(
    "return 1\n//# sourceURL=file:///evil.js",
  ),
  evalSourceURL: eval("(() => 1)\n//# sourceURL=file:///evil2.js"),
  indirectEvalSourceURL: (0, eval)("(() => 1)\n//# sourceURL=https://x/y.js"),
};
for (const [name, f] of Object.entries(cases)) {
  try {
    console.log(name, await keep({ m: f }));
  } catch (e) {
    console.log(name, (e as Error).message);
  }
}
