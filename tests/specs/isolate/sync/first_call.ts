// The first call, right after the import: the import waits for the worker
// to start and the entry to load, so the call finds it ready.
import { ready } from "./vendor/sync/slow.ts";

console.log(ready());
