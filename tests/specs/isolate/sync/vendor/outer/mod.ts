// An async sandbox that imports a sync one: its calls into it block its
// own worker, and return values.
import { add } from "../inner_sync/mod.ts";

export function innerAdd(a: number, b: number): string {
  const sum = add(a, b);
  return `${typeof sum} ${sum}`;
}
