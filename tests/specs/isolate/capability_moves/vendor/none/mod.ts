// A sandbox granted nothing: what it writes, it writes through roots.
export async function move(
  root: Ende.Root,
  from: string,
  to: string,
): Promise<string> {
  await root.rename(from, to);
  return "moved";
}

export async function write(root: Ende.Root, name: string): Promise<string> {
  await root.writeTextFile(name, "sandbox");
  return "written";
}

// Stages a folder holding `x` and moves it to `d`.
export async function stageAndMove(root: Ende.Root): Promise<string> {
  await root.mkdir("stage");
  await root.writeTextFile("stage/x", "sandbox");
  await root.rename("stage", "d");
  return "moved";
}
