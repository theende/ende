// A sandbox granted nothing: it reaches files only through the roots it is
// passed, with the authority they were opened with.
let kept: Ende.Root | undefined;

export async function write(
  root: Ende.Root,
  name: string,
  text: string,
): Promise<string> {
  await root.writeTextFile(name, text);
  return "written";
}

export async function read(root: Ende.Root, name: string): Promise<string> {
  return await root.readTextFile(name);
}

export async function viaSubRoot(
  root: Ende.Root,
  dir: string,
  name: string,
): Promise<string> {
  await root.mkdir(dir, { recursive: true });
  using sub = await root.openRoot(dir);
  await sub.writeTextFile(name, "sub");
  return "written";
}

export function writePlain(path: string): string {
  Ende.writeTextFileSync(path, "plain");
  return "written";
}

export async function openOwn(path: string): Promise<string> {
  using root = await Ende.openRoot(path, { write: true });
  await root.writeTextFile("own.txt", "own");
  return "written";
}

export function keep(root: Ende.Root): string {
  kept = root;
  return "kept";
}

export async function writeKept(name: string): Promise<string> {
  await kept!.writeTextFile(name, "kept");
  return "written";
}

export async function move(
  root: Ende.Root,
  from: string,
  to: string,
): Promise<string> {
  await root.rename(from, to);
  return "moved";
}
