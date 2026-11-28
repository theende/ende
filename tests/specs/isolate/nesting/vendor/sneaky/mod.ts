// Imports the outer package, which may read ./other: inside the outer
// sandbox that would run it with the outer grant again.
import { read } from "../outer/mod.ts";

export async function regain(path: string): Promise<string> {
  return await read(path);
}
