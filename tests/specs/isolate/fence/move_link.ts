import { moveLinks } from "./sandboxed/mod.ts";

// A file outside the sandbox's grants, and links to it the app made in
// the sandbox's `out` (see moveLinks).
Ende.mkdirSync("elsewhere");
const target = `${Ende.cwd()}/elsewhere/target.txt`;
Ende.writeTextFileSync(target, "outside");
Ende.chmodSync(target, 0o644);
Ende.utimeSync(target, 1000, 1000);
Ende.symlinkSync("store", "linked");
Ende.writeTextFileSync("out/data", "in");
Ende.symlinkSync(`${Ende.cwd()}/out/data`, "out/in");
for (const link of ["out/l", "out/l2", "out/l3"]) {
  Ende.symlinkSync(target, link);
}
const state = () => {
  const info = Ende.statSync(target);
  return [Ende.readTextFileSync(target), info.mode, info.mtime?.getTime()]
    .join(" ");
};
const before = state();

for (const line of await moveLinks()) console.log(line);
console.log("outside file unchanged:", state() === before);
