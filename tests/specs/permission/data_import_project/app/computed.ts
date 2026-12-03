// A dynamic import with a computed path needs read access, inside the
// project folder too, as before.
const path = ["./data", "txt"].join(".");
try {
  const mod = await import(path, { with: { type: "text" } });
  console.log(mod.default.trim());
} catch (err) {
  console.log((err as Error).message);
}
