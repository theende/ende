// A dynamic import with a string literal is statically analyzable, so it is
// checked as a static import is.
try {
  const mod = await import("../outside/secret.txt", {
    with: { type: "text" },
  });
  console.log(mod.default.trim());
} catch (err) {
  console.log((err as Error).message);
}
