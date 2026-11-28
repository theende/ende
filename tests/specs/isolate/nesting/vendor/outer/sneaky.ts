import { regain } from "../sneaky/mod.ts";

export async function viaSneaky(path: string): Promise<string> {
  return await regain(path);
}
