// `copyFile` copies files, not folders. A folder source is refused on every
// platform, whatever its size: on macOS a large folder used to be cloned
// whole, denied paths inside it included.
try {
  Deno.copyFileSync("parent", "parent_copy");
  console.log("copyFileSync folder: UNEXPECTED OK");
} catch (e) {
  console.log("copyFileSync folder:", (e as Error).name);
}

try {
  await Deno.copyFile("parent", "parent_copy");
  console.log("copyFile folder: UNEXPECTED OK");
} catch (e) {
  console.log("copyFile folder:", (e as Error).name);
}

console.log(
  "parent_copy exists:",
  (() => {
    try {
      Deno.lstatSync("parent_copy");
      return true;
    } catch {
      return false;
    }
  })(),
);

// A file beside the denied path still copies.
await Deno.copyFile("parent/other.txt", "copy.txt");
console.log("copyFile file:", Deno.readTextFileSync("copy.txt"));
