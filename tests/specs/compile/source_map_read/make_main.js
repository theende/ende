// Writes main.js, whose inline map names secret/secret.txt by its absolute
// URL, which the compiled binary doesn't embed and reads from disk.
const url = new URL("secret/secret.txt", import.meta.url).href;
const map = btoa(
  JSON.stringify({ version: 3, sources: [url], names: [], mappings: "AACA" }),
);
Deno.writeTextFileSync(
  new URL("main.js", import.meta.url),
  `throw new Error("boom");
//# sourceMappingURL=data:application/json;base64,${map}
`,
);
