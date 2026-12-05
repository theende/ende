import { swap } from "extension:@sec/mover";

// An extension's thread is labelled as a sandbox's: it can't move a folder
// holding a link out of its grants onto the path its inner grant follows.
Deno.mkdirSync("elsewhere");
const target = `${Deno.cwd()}/elsewhere/target.txt`;
Deno.writeTextFileSync(target, "outside");
Deno.mkdirSync("nest/staging");
Deno.symlinkSync(target, "nest/staging/linked");
for (const line of await swap()) console.log(line);
console.log(
  "outside file unchanged:",
  Deno.readTextFileSync(target) === "outside",
);
