try {
  await import("./private/mod.ts");
} catch (err) {
  console.log((err as Error).message);
}
