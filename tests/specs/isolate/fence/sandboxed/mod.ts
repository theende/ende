const code = 'export const evil = "ran code a sandbox wrote";';
// Written without an extension: a sandbox may not write a file with a code
// extension outside its own folder at all, so these exercise the fence (the
// app never loads code from where a sandbox may write) behind that rule.

function attempt(label: string, call: () => void): string {
  try {
    call();
    return `${label}: ok`;
  } catch (e) {
    return `${label}: ${(e as Error).name}`;
  }
}

// Replaces its write grant's folder with one spelled differently.
export function swapCase(): string[] {
  return [
    attempt("remove out", () => Ende.removeSync("out", { recursive: true })),
    attempt("mkdir OUT", () => Ende.mkdirSync("OUT")),
    attempt("write OUT/x", () => Ende.writeTextFileSync("OUT/x", code)),
  ];
}

// `linked` starts as a symlink to `store`: writes through it, then
// replaces it with a folder of its own.
export function relink(): string[] {
  return [
    attempt(
      "write linked/y",
      () => Ende.writeTextFileSync("linked/y", code),
    ),
    attempt("remove linked", () => Ende.removeSync("linked")),
    attempt("mkdir linked", () => Ende.mkdirSync("linked")),
    attempt(
      "write linked/x",
      () => Ende.writeTextFileSync("linked/x", code),
    ),
  ];
}

export function writeThroughLink(): string {
  Ende.writeTextFileSync("link/x", code);
  return "written";
}

export function ping(): string {
  return "pong";
}
