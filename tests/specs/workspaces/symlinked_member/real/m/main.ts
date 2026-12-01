import { home } from "./vendor/z/mod.ts";

try {
  console.log(`home: ${await home()}`);
} catch (err) {
  console.log(`sandboxed: ${(err as Error).name}`);
}
