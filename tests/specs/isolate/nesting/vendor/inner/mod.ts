// The package of a rule that the outer package imports: it runs in a
// sandbox of its own, nested in the outer one.
export function readIn(path: string): string {
  return Ende.readTextFileSync(path);
}

export async function readThrough(
  root: Ende.Root,
  name: string,
): Promise<string> {
  return await root.readTextFile(name);
}

export async function openOwn(path: string, name: string): Promise<string> {
  using root = await Ende.openRoot(path);
  return await root.readTextFile(name);
}
