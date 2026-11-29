import { dyn } from "https://localhost:5545/isolate/dyn.ts";

// Inside the broad sandbox, computed imports: one of its own module by its
// own URL, then the same module through a redirect from the strict prefix,
// which runs nested, under the strict rule.
const base = "https://localhost:5545/isolate/";
console.log("own:", await dyn(base + "reads.ts"));
console.log("via strict/:", await dyn(base + "strict/" + "mod.ts"));
