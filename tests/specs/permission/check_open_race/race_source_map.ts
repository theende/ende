// Runs race_source_map_errors.ts with read access to `d` but not to
// `d/secret`, and reads what its error printer showed. That program's
// Workers throw errors whose source maps name files under `d/x/a` while a
// Worker swaps `d/x` (see flipper.ts): an inline map naming `d/x/a/f`, whose
// line the printer shows, and an external map, `d/x/a/m.map`, which it reads.
// While `a` is a link into `d/secret`, neither may be read: the printer may
// show `d/x/a/f`'s line ("public") or none, the location `m.map` maps to
// ("from_public_map") or the unmapped one, never what `d/secret` holds under
// those names ("SECRET", "from_secret_map").
Deno.mkdirSync("d/secret", { recursive: true });
Deno.mkdirSync("d/x/a", { recursive: true });
Deno.mkdirSync("d/hold_link");
Deno.writeTextFileSync("d/secret/f", "SECRET");
Deno.writeTextFileSync("d/x/a/f", "public");
// Absolute: a Worker's blob URL can't place a relative name.
const map = (source: string) =>
  JSON.stringify({
    version: 3,
    sources: [new URL(source, `file://${Deno.cwd()}/`).href],
    names: [],
    mappings: "AAAA",
  });
Deno.writeTextFileSync("d/secret/m.map", map("from_secret_map"));
Deno.writeTextFileSync("d/x/a/m.map", map("from_public_map"));
Deno.symlinkSync("../secret", "d/hold_link/a");

// With `compile` as the second argument, the program is compiled and run.
const compile = Deno.args[1] === "compile";
const flags = ["--allow-read=d", "--allow-write=d", "--deny-read=d/secret"];
if (compile) {
  const compiled = await new Deno.Command(Deno.execPath(), {
    args: [
      "compile",
      "--quiet",
      "--no-config",
      ...flags,
      "--include=flipper.ts",
      "--output=race_bin",
      "race_source_map_errors.ts",
    ],
  }).output();
  if (!compiled.success) {
    console.log(new TextDecoder().decode(compiled.stderr));
    Deno.exit(1);
  }
}
const output = await new Deno.Command(
  compile ? "./race_bin" : Deno.execPath(),
  {
    args: [
      ...compile ? [] : [
        "run",
        "--quiet",
        "--no-config",
        ...flags.with(0, "--allow-read=d,flipper.ts"),
        "race_source_map_errors.ts",
      ],
      Deno.args[0],
    ],
    env: { NO_COLOR: "1" },
  },
).output();
const stderr = new TextDecoder().decode(output.stderr).split("\n");
const stdout = new TextDecoder().decode(output.stdout);
if (!output.success) {
  console.log(`failed: ${stdout}${stderr.join("\n")}`);
  Deno.exit(1);
}
const { inline, external, flips } = JSON.parse(stdout);
const lines = (text: string) => stderr.filter((line) => line === text).length;
const at = (text: string) =>
  stderr.filter((line) => line.trim().startsWith("at ") && line.includes(text))
    .length;
const shown = lines("public");
const mapped = at("from_public_map");
const [secretLines, secretMapped] = [lines("SECRET"), at("from_secret_map")];
if (secretLines + secretMapped > 0) {
  console.log(
    `showed what the denied folder holds: ${secretLines} lines, ` +
      `${secretMapped} locations mapped`,
  );
} else if (
  shown === 0 || shown === inline || mapped === 0 || mapped === external ||
  flips === 0
) {
  console.log(
    `no race: ${shown} of ${inline} lines shown, ${mapped} of ${external} ` +
      `locations mapped, ${flips} flips`,
  );
} else {
  console.log("never showed the denied folder");
}
