// `ende test` has no main module: without a config, the project folder is
// the current folder.
import text from "./data.txt" with { type: "text" };

Deno.test("inside", () => {
  console.log(text.trim());
});
