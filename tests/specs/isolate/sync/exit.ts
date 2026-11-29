import { add, exit } from "./vendor/sync/mod.ts";

// A sandbox whose worker stops during a sync call fails that call, and
// later ones, instead of leaving the app waiting.
try {
  exit();
} catch (e) {
  console.log((e as Error).message);
}
try {
  add(1, 2);
} catch (e) {
  console.log((e as Error).message);
}
