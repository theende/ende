import { readIn } from "./vendor/inner/mod.ts";
import {
  innerIsProxied,
  innerOpensRoot,
  read,
  rootToInner,
  viaInner,
} from "./vendor/outer/mod.ts";
import { show } from "./show.ts";

// The outer sandbox reads what its grant allows.
await show("outer reads data", () => read("data/d.txt"));
await show("outer reads other", () => read("other/o.txt"));
await show("inner is proxied", () => innerIsProxied());
// The inner sandbox, nested in it, gets its own grant ∩ the outer's.
await show("inner reads data", () => viaInner("data/d.txt"));
await show("inner reads more", () => viaInner("more/m.txt"));
// It can't regain the outer's grant: not directly, not by opening a root.
await show("inner reads other", () => viaInner("other/o.txt"));
await show("inner opens a root", () => innerOpensRoot("other", "o.txt"));
// A root the outer sandbox passes it carries the outer's authority.
await show("outer passes a root", () => rootToInner("other", "o.txt"));
// Imported by the app, the same package runs in a sandbox of its own,
// narrowed only by the app.
await show("inner from the app reads more", () => readIn("more/m.txt"));
await show("inner from the app reads other", () => readIn("other/o.txt"));
