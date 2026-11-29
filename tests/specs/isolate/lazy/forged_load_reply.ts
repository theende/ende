import { f } from "./vendor/forged/mod.ts";

for (const label of ["first", "again"]) {
  try {
    console.log(label, f());
  } catch (e) {
    console.log(label, "threw", (e as Error).name, (e as Error).message);
  }
}
