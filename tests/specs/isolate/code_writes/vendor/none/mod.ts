// A sandbox granted nothing, writing through a write root on a data folder.
export async function write(root: Ende.Root, name: string): Promise<string> {
  await root.writeTextFile(name, "export {};\n");
  return "written";
}

export async function rename(
  root: Ende.Root,
  from: string,
  to: string,
): Promise<string> {
  await root.rename(from, to);
  return "renamed";
}

export async function create(root: Ende.Root, name: string): Promise<string> {
  using file = await root.open(name, { write: true, create: true });
  return `created ${file.constructor.name}`;
}

export async function writeExecutable(
  root: Ende.Root,
  name: string,
): Promise<string> {
  await root.writeTextFile(name, "echo hi\n", { mode: 0o755 });
  return "written";
}
