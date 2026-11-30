try {
  await import("./util.ts");
} catch (err) {
  console.log(
    (err as Error).message.includes("Did you mean") ? "hint" : "no hint",
  );
}
