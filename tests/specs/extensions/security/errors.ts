import { ctor, forged, hasOwn, proto } from "extension:@sec/errors";
for (const call of [hasOwn, ctor, proto]) {
  try {
    await call();
  } catch (e) {
    console.log(e instanceof Error, (e as Error).name, (e as Error).message);
  }
}
// A malformed error rejects the call; it doesn't crash the app.
for (let shape = 0; shape < 3; shape++) {
  try {
    await forged(shape);
  } catch (e) {
    console.log(
      e instanceof Error ? `${(e as Error).name}: ${(e as Error).message}` : e,
    );
  }
}
setTimeout(() => console.log("host still alive"), 50);
