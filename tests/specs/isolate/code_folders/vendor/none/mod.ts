// A sandbox granted nothing: it writes only through the roots it is passed.
export async function write(root: Ende.Root, name: string): Promise<string> {
  await root.writeTextFile(name, "console.log('rewritten');\n");
  return "written";
}

export async function read(root: Ende.Root, name: string): Promise<string> {
  return (await root.readTextFile(name)).trim();
}
