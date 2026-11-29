import { toClass, toNumber, toObject } from "./vendor/lazy/reassigned.ts";

console.log("imported");
for (
  const [name, f] of [["toClass", toClass], ["toObject", toObject], [
    "toNumber",
    toNumber,
  ]] as const
) {
  try {
    await f();
  } catch (error) {
    console.log(
      `${name}: ${(error as Error).name}: ${(error as Error).message}`,
    );
  }
}
