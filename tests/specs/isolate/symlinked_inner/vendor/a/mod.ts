// The outer folder rule, granted ./data. ./b/ is another rule's folder.
import { inside, readData } from "./b/mod.ts";

export async function readHere(): Promise<string> {
  return (await Ende.readTextFile("data/x.txt")).trim();
}

// ./b/ runs in a sandbox nested in this one: a call into it is async,
// even of a function that isn't.
export async function viaA(): Promise<string> {
  const where = inside() instanceof Promise ? "nested" : "in this sandbox";
  return `${where}: ${await readData()}`;
}
