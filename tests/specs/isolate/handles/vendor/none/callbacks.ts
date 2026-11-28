// A sandbox granted nothing: it reads only through what the app hands it.
export async function readThrough(
  read: (path: string) => Promise<string>,
): Promise<string> {
  const text = await read("secret.txt");
  let direct: string;
  try {
    Ende.readTextFileSync("secret.txt");
    direct = "read";
  } catch (e) {
    direct = (e as Error).name;
  }
  return `${text.trim()} ${direct}`;
}

export async function readWith(
  source: { read(path: string): Promise<string> },
): Promise<string> {
  return (await source.read("secret.txt")).trim();
}

// A function it returns runs here, with its permissions.
export function reader(): (path: string) => string {
  return (path) => Ende.readTextFileSync(path);
}
