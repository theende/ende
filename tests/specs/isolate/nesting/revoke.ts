import { revokeThenInner, viaInner } from "./vendor/outer/mod.ts";
import { show } from "./show.ts";

// The outer sandbox's revoke reaches the sandbox nested in it.
await show("before", () => viaInner("data/d.txt"));
await show("after the outer revokes", () => revokeThenInner("data/d.txt"));
