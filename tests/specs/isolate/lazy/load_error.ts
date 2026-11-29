import { f } from "./vendor/broken/mod.ts";

console.log("imported");
for (let i = 0; i < 3; i++) {
  try {
    await f();
  } catch (error) {
    console.log(
      `call ${i}: ${(error as Error).name}: ${(error as Error).message}`,
    );
  }
}
