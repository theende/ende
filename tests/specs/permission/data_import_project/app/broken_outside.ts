// A module outside the project folder isn't read, so its syntax error isn't shown.
try {
  await import("../outside/broken.ts");
} catch (err) {
  console.log((err as Error).message);
}
