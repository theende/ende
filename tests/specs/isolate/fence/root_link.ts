import { moveLinkThroughRoot } from "./sandboxed/mod.ts";

// A file outside the sandbox's grants, and a link to it the app made in
// `box`, which it hands to the sandbox as a write root.
Ende.mkdirSync("elsewhere");
const target = `${Ende.cwd()}/elsewhere/target.txt`;
Ende.writeTextFileSync(target, "outside");
Ende.mkdirSync("box");
Ende.symlinkSync(target, "box/l");
const box = await Ende.openRoot("box", { write: true });

for (const line of await moveLinkThroughRoot(box)) console.log(line);
console.log("outside file:", Ende.readTextFileSync(target));
