import { f } from "./vendor/lazy_sync/broken.ts";

console.log("imported");
for (let i = 0; i < 2; i++) {
  try {
    f();
  } catch (error) {
    console.log(
      `call ${i}: ${(error as Error).name}: ${(error as Error).message}`,
    );
  }
}
