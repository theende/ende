// A blob worker needs no read access to start; its map names the secret.
const url = new URL("../outside/secret.txt", import.meta.url).href;
const map = btoa(
  JSON.stringify({ version: 3, sources: [url], names: [], mappings: "AACA" }),
);
const code = `throw new Error("boom");
//# sourceMappingURL=data:application/json;base64,${map}`;
new Worker(
  URL.createObjectURL(new Blob([code], { type: "text/javascript" })),
  { type: "module" },
);
