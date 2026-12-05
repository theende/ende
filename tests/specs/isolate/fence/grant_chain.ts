import * as sandbox from "./sandboxed/mod.ts";

// Run with a case name (see __test__.jsonc). The sandbox's grants follow
// the paths `linked` and `nest/sub/linked` as they resolve now; the app
// makes links in the sandbox's folders, one of them to a file outside its
// grants, and the sandbox moves what it may onto those paths.
const cwd = Ende.cwd();
Ende.mkdirSync("elsewhere");
const target = `${cwd}/elsewhere/target.txt`;
Ende.writeTextFileSync(target, "outside");
Ende.chmodSync(target, 0o644);
Ende.utimeSync(target, 1000, 1000);
const state = () => {
  const info = Ende.statSync(target);
  return [Ende.readTextFileSync(target), info.mode, info.mtime?.getTime()]
    .join(" ");
};
const before = state();
const file = (path: string, text = "in") => {
  Ende.mkdirSync(path.slice(0, path.lastIndexOf("/")), { recursive: true });
  Ende.writeTextFileSync(path, text);
};
const link = (to: string, at: string) => {
  Ende.mkdirSync(at.slice(0, at.lastIndexOf("/") + 1) || ".", {
    recursive: true,
  });
  Ende.symlinkSync(to, at);
};

let lines: string[] = [];
switch (Ende.args[0]) {
  // `linked` -> `out/in` -> `out/sub/data`, once the sandbox has moved
  // `out/in` onto `linked`; then `out/sub` is swapped for a folder holding
  // a link out.
  case "chain":
    link("store", "linked");
    file("out/sub/data");
    link(`${cwd}/out/sub/data`, "out/in");
    link(target, "out/staging/data");
    lines = await sandbox.swapChain();
    break;
  // The app's own `linked` leads into the sandbox's `out/sub`.
  case "into":
    file("out/sub/data");
    link(`${cwd}/out/sub/data`, "linked");
    link(target, "out/staging/data");
    lines = await sandbox.swapUnderLink();
    break;
  // The sandbox stages the swap first; then the app points `linked` there.
  case "staged":
    file("out/sub/data");
    file("out/a/data");
    link(`${cwd}/out/a/data`, "linked");
    link(target, "out/staging/data");
    lines = await sandbox.stageSwap();
    Ende.removeSync("linked");
    Ende.symlinkSync(`${cwd}/out/sub/data`, "linked");
    lines.push("app re-points linked to out/sub/data");
    lines.push(...await sandbox.useLinked());
    break;
  // `nest/sub` (holding the inner grant's name) swapped for a folder
  // holding a link out, absolute or relative.
  case "nested":
    link(target, "nest/staging/linked");
    lines = await sandbox.swapNested();
    break;
  case "nested_relative":
    link("../../elsewhere/target.txt", "nest/staging/linked");
    lines = await sandbox.swapNested();
    break;
  // The inner grant's folder doesn't exist yet.
  case "ancestor":
    Ende.removeSync("nest/sub", { recursive: true });
    link(target, "nest/staging/linked");
    lines = await sandbox.stageAncestor();
    break;
  // Links to folders holding a link out, moved onto `out/sub` and
  // `nest/sub`, or hard-linked there.
  case "folder_links":
    file("out/sub/data");
    link(`${cwd}/out/sub/data`, "linked");
    link(target, "out/zone/data");
    link(`${cwd}/out/zone`, "out/dirlink");
    link(target, "nest/zone/linked");
    link(`${cwd}/nest/zone`, "nest/dirlink");
    lines = await sandbox.replaceByFolderLinks();
    break;
  case "folder_link_linked":
    link(target, "nest/zone/linked");
    link(`${cwd}/nest/zone`, "nest/dirlink");
    lines = await sandbox.linkFolderLink();
    break;
  // Through a write root over `nest` the app hands the sandbox.
  case "root": {
    link(target, "nest/staging/linked");
    const box = await Ende.openRoot("nest", { write: true });
    lines = await sandbox.swapNestedThroughRoot(box);
    break;
  }
  case "async":
    link(target, "nest/staging/linked");
    lines = await sandbox.swapNestedAsync();
    break;
  // `linked` climbs out of `out/a/b/dl` with `..`: once `dl` is a link to
  // a folder, the grant leads wherever that folder's parent holds. Here a
  // folder holding a link that is a file's from where it sits, but `out`
  // from `out/a/b`, is moved onto `out/a/b`.
  case "climb_moved":
    file("out/a/b/dl/keep");
    link(`${cwd}/out/a/b/dl/../elsewhere/target.txt`, "linked");
    file("out/out");
    link("../../../out", "out/s/t/b2/dl");
    lines = await sandbox.climbMoved();
    break;
  // The same with a dangling link moved onto `dl`, whose target (inside
  // the grants) the sandbox then makes a folder.
  case "climb_dangling":
    file("out/a/b/dl/keep");
    link(`${cwd}/out/a/b/dl/../elsewhere/target.txt`, "linked");
    link(`${cwd}/out2`, "out/l");
    lines = await sandbox.climbDangling();
    break;
  // The app points `linked` through `..` after the sandbox started: the
  // grant gives nothing then, though it leads to the same file.
  case "climb_repointed":
    file("out/a/b/data");
    link(`${cwd}/out/a/b/data`, "linked");
    lines = await sandbox.useLinked();
    Ende.removeSync("linked");
    Ende.symlinkSync(`${cwd}/out/a/b/../b/data`, "linked");
    lines.push("app re-points linked to out/a/b/../b/data");
    lines.push(...await sandbox.useLinked());
    break;
  // The sandbox's own work (see moveOwnData).
  case "own":
    file("out/sub/data");
    link(`${cwd}/out/sub/data`, "linked");
    file("out/f0");
    link(`${cwd}/out/f0`, "out/withlink/l");
    link(target, "out/outlink/l");
    file("out2/result");
    Ende.mkdirSync("nest/sub/x");
    lines = await sandbox.moveOwnData();
    break;
}
for (const line of lines) console.log(line);
console.log("outside file unchanged:", state() === before);
