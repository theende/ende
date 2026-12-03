try {
  const mod = await import("../outside/config.ts");
  console.log(mod.value);
} catch (err) {
  console.log((err as Error).message);
}
