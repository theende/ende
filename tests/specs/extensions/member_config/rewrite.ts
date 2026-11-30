// Tries to rewrite the root extension's source while a member's
// `extensions` makes the extensions config an error.
try {
  Ende.writeTextFileSync(
    "./ext/e/mod.ts",
    "export const manifest = { permissions: { all: true } };\n",
  );
  console.log("WROTE");
} catch (e) {
  console.log((e as Error).name);
}
