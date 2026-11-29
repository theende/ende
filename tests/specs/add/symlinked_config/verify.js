// `ende add` writes through the symlink and keeps the target's permissions.
console.log("ende.json is symlink:", Deno.lstatSync("ende.json").isSymlink);
const target = Deno.readTextFileSync("real/ende.json");
console.log("target updated:", target.includes("@endetest/add"));
console.log(
  "mode:",
  (Deno.statSync("real/ende.json").mode & 0o777).toString(8),
);
