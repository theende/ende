// An extensionless file is parsed as JavaScript, and its parse error would
// quote it: from outside the project folder it needs read access.
try {
  await import("../outside/netrc");
} catch (err) {
  console.log((err as Error).message);
}
