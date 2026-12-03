try {
  await import("./broken.ts");
} catch (err) {
  console.log((err as Error).message);
}
