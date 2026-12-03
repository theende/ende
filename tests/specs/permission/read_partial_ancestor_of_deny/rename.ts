// Renaming a folder moves everything inside it, so a `--deny-read` (or
// `--ignore-read`) path inside the folder must block the rename. Otherwise
// the denied files could be read at their new place.
function report(label: string, e: unknown) {
  console.log(`${label}: ${(e as Error).name}: ${(e as Error).message}`);
}

try {
  Deno.renameSync("parent", "moved");
  console.log("renameSync parent: UNEXPECTED OK");
} catch (e) {
  report("renameSync parent", e);
}

try {
  await Deno.rename("parent", "moved");
  console.log("rename parent: UNEXPECTED OK");
} catch (e) {
  report("rename parent", e);
}

// Nothing moved.
console.log(
  "moved exists:",
  (() => {
    try {
      Deno.statSync("moved");
      return true;
    } catch {
      return false;
    }
  })(),
);
console.log("parent is a directory:", Deno.statSync("parent").isDirectory);

// A file next to the denied path still renames.
Deno.renameSync("parent/other.txt", "parent/other2.txt");
console.log("rename file beside denied path: ok");

// So does a folder with nothing denied inside it.
Deno.mkdirSync("unrelated");
Deno.writeTextFileSync("unrelated/a.txt", "a");
Deno.renameSync("unrelated", "unrelated2");
await Deno.rename("unrelated2", "unrelated3");
console.log(
  "rename unrelated folder:",
  Deno.readTextFileSync("unrelated3/a.txt"),
);
