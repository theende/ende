import { innerAdd } from "./vendor/outer/mod.ts";
import {
  ownToInnerSync,
  relayToInnerAsync,
  relayToInnerSync,
  viaInnerAsync,
  viaInnerSync,
} from "./vendor/outer_sync/mod.ts";

// An async sandbox's calls into a sync one nested in it return values.
console.log(await innerAdd(2, 3));
// A sync sandbox's calls into a sync one, and into an async one.
console.log(viaInnerSync(4));
console.log(viaInnerAsync("awaited"));
// The app's callback, handed on to the sync inner sandbox: the outer one
// waits for that call, so it refuses.
console.log(relayToInnerSync(() => "from the app"));
// Handed on to the async inner sandbox: the outer passes the call on, and
// the app, waiting for the outer one, refuses.
console.log(relayToInnerAsync(() => "from the app"));
// The outer sandbox's own function, while it waits.
console.log(ownToInnerSync());
