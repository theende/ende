import { show } from "./show.ts";

// A nested package importing the outer package would run it inside itself,
// in a cycle: refused.
await show(
  "inner imports the outer package",
  async () =>
    (await import("./vendor/outer/sneaky.ts")).viaSneaky("other/o.txt"),
);
