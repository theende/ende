try {
  await import("./vendor/mixed/mod.ts");
} catch (error) {
  console.log((error as Error).message);
}
