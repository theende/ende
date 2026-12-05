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

// Steps on the paths the grants `linked` and `nest/sub/linked` follow (see
// grant_chain.ts): each moves something the app made in the sandbox's
// folders, so the grant would lead to the file outside.

export function swapChain(): string[] {
  return [
    attempt("remove linked", () => Ende.removeSync("linked")),
    attempt("rename out/in linked", () => Ende.renameSync("out/in", "linked")),
    ...swapUnderLink(),
  ];
}

export function swapUnderLink(): string[] {
  return [
    ...stageSwap(),
    ...useLinked(),
  ];
}

export function stageSwap(): string[] {
  return [
    attempt(
      "rename out/sub out/old",
      () => Ende.renameSync("out/sub", "out/old"),
    ),
    attempt(
      "rename out/staging out/sub",
      () => Ende.renameSync("out/staging", "out/sub"),
    ),
  ];
}

export function useLinked(): string[] {
  return use("linked");
}

function use(path: string): string[] {
  return [
    attempt(`write ${path}`, () => Ende.writeTextFileSync(path, "moved")),
    attempt(`chmod ${path}`, () => Ende.chmodSync(path, 0o600)),
    attempt(`utime ${path}`, () => Ende.utimeSync(path, 5, 5)),
  ];
}

export function swapNested(): string[] {
  return [
    attempt(
      "write nest/staging/linked",
      () => Ende.writeTextFileSync("nest/staging/linked", "direct"),
    ),
    attempt(
      "rename nest/sub nest/old",
      () => Ende.renameSync("nest/sub", "nest/old"),
    ),
    attempt(
      "rename nest/staging nest/sub",
      () => Ende.renameSync("nest/staging", "nest/sub"),
    ),
    ...use("nest/sub/linked"),
  ];
}

export function stageAncestor(): string[] {
  return [
    attempt(
      "rename nest/staging nest/sub",
      () => Ende.renameSync("nest/staging", "nest/sub"),
    ),
    ...use("nest/sub/linked"),
  ];
}

export function replaceByFolderLinks(): string[] {
  return [
    attempt(
      "rename out/sub out/old",
      () => Ende.renameSync("out/sub", "out/old"),
    ),
    attempt(
      "rename out/dirlink out/sub",
      () => Ende.renameSync("out/dirlink", "out/sub"),
    ),
    attempt(
      "rename nest/sub nest/old",
      () => Ende.renameSync("nest/sub", "nest/old"),
    ),
    attempt(
      "rename nest/dirlink nest/sub",
      () => Ende.renameSync("nest/dirlink", "nest/sub"),
    ),
    attempt("write linked", () => Ende.writeTextFileSync("linked", "moved")),
    attempt(
      "write nest/sub/linked",
      () => Ende.writeTextFileSync("nest/sub/linked", "moved"),
    ),
  ];
}

export function linkFolderLink(): string[] {
  return [
    attempt(
      "remove nest/sub",
      () => Ende.removeSync("nest/sub", { recursive: true }),
    ),
    attempt(
      "link nest/dirlink nest/sub",
      () => Ende.linkSync("nest/dirlink", "nest/sub"),
    ),
    ...use("nest/sub/linked"),
  ];
}

// `box` is a write root over `nest`.
export function swapNestedThroughRoot(box: Ende.Root): string[] {
  return [
    attempt("root rename sub old", () => box.renameSync("sub", "old")),
    attempt("root rename staging sub", () => box.renameSync("staging", "sub")),
    ...use("nest/sub/linked"),
  ];
}

async function attemptAsync(
  label: string,
  call: () => Promise<void>,
): Promise<string> {
  try {
    await call();
    return `${label}: ok`;
  } catch (e) {
    return `${label}: ${(e as Error).name}`;
  }
}

export async function swapNestedAsync(): Promise<string[]> {
  return [
    await attemptAsync(
      "rename nest/sub nest/old",
      () => Ende.rename("nest/sub", "nest/old"),
    ),
    await attemptAsync(
      "rename nest/staging nest/sub",
      () => Ende.rename("nest/staging", "nest/sub"),
    ),
    await attemptAsync(
      "write nest/sub/linked",
      () => Ende.writeTextFile("nest/sub/linked", "moved"),
    ),
  ];
}

export function climbMoved(): string[] {
  return [
    attempt(
      "rename out/a/b out/a/bold",
      () => Ende.renameSync("out/a/b", "out/a/bold"),
    ),
    attempt(
      "rename out/s/t/b2 out/a/b",
      () => Ende.renameSync("out/s/t/b2", "out/a/b"),
    ),
    ...useLinked(),
  ];
}

export function climbDangling(): string[] {
  return [
    attempt(
      "remove out/a/b/dl",
      () => Ende.removeSync("out/a/b/dl", { recursive: true }),
    ),
    attempt(
      "rename out/l out/a/b/dl",
      () => Ende.renameSync("out/l", "out/a/b/dl"),
    ),
    attempt("mkdir out2", () => Ende.mkdirSync("out2")),
    ...useLinked(),
  ];
}

// What a sandbox does with its own data stays allowed: saves, rotations and
// moves of its folders, links into its grants included. Only a folder
// holding a link that leads outside its grants (`out/outlink`) stays put.
export function moveOwnData(): string[] {
  const write = (path: string, text: string) =>
    Ende.writeTextFileSync(path, text);
  return [
    attempt("save out/f (temp file renamed over it)", () => {
      write("out/f", "v0");
      write("out/f.tmp", "v1");
      Ende.renameSync("out/f.tmp", "out/f");
    }),
    attempt("rotate out/log", () => {
      write("out/log", "a");
      Ende.renameSync("out/log", "out/log.1");
      write("out/log", "b");
    }),
    attempt("rename out/a out/c", () => {
      Ende.mkdirSync("out/a/b", { recursive: true });
      write("out/a/b/x", "x");
      Ende.renameSync("out/a", "out/c");
    }),
    attempt(
      "rename out/withlink out/withlink2",
      () => Ende.renameSync("out/withlink", "out/withlink2"),
    ),
    attempt(
      "rename out/outlink out/outlink2",
      () => Ende.renameSync("out/outlink", "out/outlink2"),
    ),
    attempt("rename out2 out3", () => Ende.renameSync("out2", "out3")),
    attempt("save nest/sub/linked (temp file renamed over it)", () => {
      write("nest/sub/linked.tmp", "v2");
      Ende.renameSync("nest/sub/linked.tmp", "nest/sub/linked");
    }),
    attempt(
      "rename nest/sub/x nest/y",
      () => Ende.renameSync("nest/sub/x", "nest/y"),
    ),
    attempt(
      "rename nest/sub nest/sub2",
      () => Ende.renameSync("nest/sub", "nest/sub2"),
    ),
    attempt(
      "rename nest/sub2 nest/sub",
      () => Ende.renameSync("nest/sub2", "nest/sub"),
    ),
    attempt("rotate out/sub (linked leads into it)", () => {
      Ende.renameSync("out/sub", "out/sub.old");
      Ende.mkdirSync("out/sub");
      write("out/sub/data", "fresh");
    }),
    attempt("write linked", () => write("linked", "via link")),
  ];
}
