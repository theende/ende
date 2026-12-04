// The project is `proj` (the main module's folder); `outside` is next to it.
// `proj/d/y` links to `x`; `proj/d/pool` holds links to put in its place.
Deno.mkdirSync("outside/a", { recursive: true });
Deno.mkdirSync("proj/d/x/a", { recursive: true });
Deno.mkdirSync("proj/d/w");
Deno.mkdirSync("proj/d/pool");
Deno.writeTextFileSync("outside/a/f", "SECRET");
Deno.writeTextFileSync("outside/a/f.json", '"SECRET"');
Deno.writeTextFileSync("outside/a/m.js", 'export default "SECRET";');
Deno.writeTextFileSync("proj/d/x/a/f", "public");
Deno.writeTextFileSync("proj/d/x/a/f.json", '"public"');
Deno.writeTextFileSync("proj/d/x/a/m.js", 'export default "public";');
Deno.symlinkSync("x", "proj/d/y");
// Targets as seen from `proj/d`, where they end up.
for (let i = 0; i < 6000; i++) {
  Deno.symlinkSync("../../outside", `proj/d/pool/out${i}`);
  Deno.symlinkSync("x", `proj/d/pool/in${i}`);
}
// Modules importing a file of their own in `d/y/a` as text or bytes, and
// the literal `import()`s of them (see race_import.ts). Each file is
// imported once: a refused import of a path refuses it from then on.
const list = (type: string) =>
  Array.from({ length: 1500 }, (_, i) => {
    Deno.writeTextFileSync(`outside/a/${type}${i}`, "SECRET");
    Deno.writeTextFileSync(`proj/d/x/a/${type}${i}`, "public");
    Deno.writeTextFileSync(
      `proj/d/w/${type}${i}.js`,
      `import v from "../y/a/${type}${i}" with { type: "${type}" };\n` +
        "export default v;\n",
    );
    return `  () => import("./d/w/${type}${i}.js"),\n`;
  }).join("");
Deno.writeTextFileSync(
  "proj/imports.js",
  `export const text = [\n${list("text")}];\n` +
    `export const bytes = [\n${list("bytes")}];\n`,
);
Deno.copyFileSync("race_import.ts", "proj/race_import.ts");
Deno.copyFileSync("flip_pool.ts", "proj/flip_pool.ts");
