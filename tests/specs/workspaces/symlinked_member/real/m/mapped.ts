// "z" is mapped in this folder's own ende.json.
import { home } from "z";

try {
  console.log(`home: ${await home()}`);
} catch (err) {
  console.log(`sandboxed: ${(err as Error).name}`);
}
