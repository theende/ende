// The inner folder rule, granted nothing.
import { local } from "./helper.ts";

export async function readData(): Promise<string> {
  try {
    return (await Ende.readTextFile("data/x.txt")).trim();
  } catch (e) {
    return `${(e as Error).name}: ${(e as Error).message}`;
  }
}

// Its own modules stay inside: calling one is a plain call.
export function inside(): string {
  return local();
}
