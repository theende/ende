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

// `out/in` links into `out`; `out/l`, `out/l2` and `out/l3` link to a
// file outside the grants: moving or linking one of those to the grant
// name `linked` mustn't make the grant reach that file.
export function moveLinks(): string[] {
  return [
    attempt(
      "rename out/in out/in2",
      () => Ende.renameSync("out/in", "out/in2"),
    ),
    attempt("rename out/l linked", () => Ende.renameSync("out/l", "linked")),
    attempt("remove linked", () => Ende.removeSync("linked")),
    attempt("rename out/l2 linked", () => Ende.renameSync("out/l2", "linked")),
    attempt("link out/l3 linked", () => Ende.linkSync("out/l3", "linked")),
    attempt("write linked", () => Ende.writeTextFileSync("linked", "moved")),
    attempt("chmod linked", () => Ende.chmodSync("linked", 0o600)),
    attempt("utime linked", () => Ende.utimeSync("linked", 5, 5)),
  ];
}

// `box` is a write root the app handed over, holding the grant name
// `linked` and `l`, a link to a file outside the grants: moving `l` onto
// `linked` through the root mustn't make the grant reach that file.
export function moveLinkThroughRoot(box: Ende.Root): string[] {
  return [
    attempt("root rename l linked", () => box.renameSync("l", "linked")),
    attempt(
      "write box/linked",
      () => Ende.writeTextFileSync("box/linked", "moved"),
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
