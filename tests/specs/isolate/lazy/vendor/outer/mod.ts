import { shout } from "../inner/mod.ts";

console.log("outer: loaded");

export async function viaInner(text: string): Promise<string> {
  return `outer(${await shout(text)})`;
}
