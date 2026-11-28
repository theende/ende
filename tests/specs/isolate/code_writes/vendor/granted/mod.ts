// A sandbox granted write on ./data2 and on its own folder.
export function write(path: string): string {
  Ende.writeTextFileSync(path, "export {};\n");
  return "written";
}

export function rename(from: string, to: string): string {
  Ende.renameSync(from, to);
  return "renamed";
}

export function copy(from: string, to: string): string {
  Ende.copyFileSync(from, to);
  return "copied";
}

export function create(path: string): string {
  using file = Ende.openSync(path, { write: true, create: true });
  return `created ${file.constructor.name}`;
}

export function tempFile(suffix: string): string {
  Ende.makeTempFileSync({ dir: "data2", suffix });
  return "created";
}

export function chmod(path: string, mode: number): string {
  Ende.writeTextFileSync(path, "echo hi\n");
  Ende.chmodSync(path, mode);
  return "chmod";
}

export function writeExecutable(path: string): string {
  Ende.writeTextFileSync(path, "echo hi\n", { mode: 0o755 });
  return "written";
}

export function link(from: string, to: string): string {
  Ende.linkSync(from, to);
  return "linked";
}

export function chmodOnly(path: string, mode: number): string {
  Ende.chmodSync(path, mode);
  return "chmod";
}

export function writeOnly(path: string): string {
  Ende.writeTextFileSync(path, "#!/bin/sh\necho rewritten\n");
  return "written";
}
