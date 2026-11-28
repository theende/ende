import { openOwn, readIn, readThrough } from "../inner/mod.ts";

export function read(path: string): string {
  return Ende.readTextFileSync(path);
}

// What the inner package's proxy hands the outer package: an async
// function, whatever the inner package exports.
export async function innerIsProxied(): Promise<boolean> {
  const result = readIn("data/d.txt");
  await result;
  return result instanceof Promise;
}

export async function viaInner(path: string): Promise<string> {
  return await readIn(path);
}

export async function innerOpensRoot(
  path: string,
  name: string,
): Promise<string> {
  return await openOwn(path, name);
}

export async function rootToInner(path: string, name: string): Promise<string> {
  using root = await Ende.openRoot(path);
  return await readThrough(root, name);
}

export async function revokeThenInner(path: string): Promise<string> {
  await Ende.permissions.revoke({ name: "read", path: "data" });
  return await readIn(path);
}
