// With `enotdir`, `d/x/a` is a file, so paths through it don't resolve.
const enotdir = Deno.args[0] === "enotdir";
Deno.mkdirSync("d/secret", { recursive: true });
Deno.mkdirSync(enotdir ? "d/x" : "d/x/a", { recursive: true });
Deno.mkdirSync("d/hold_link");
Deno.mkdirSync("d/w");
Deno.writeTextFileSync("d/secret/f", "SECRET");
Deno.writeTextFileSync("d/secret/f.json", '"SECRET"');
Deno.writeTextFileSync("d/secret/m.js", 'export default "SECRET";');
if (enotdir) {
  Deno.writeTextFileSync("d/x/a", "");
} else {
  Deno.writeTextFileSync("d/x/a/f", "public");
  Deno.writeTextFileSync("d/x/a/f.json", '"public"');
  Deno.writeTextFileSync("d/x/a/m.js", 'export default "public";');
}
Deno.symlinkSync("../secret", "d/hold_link/a");
Deno.symlinkSync("x", "d/y");
