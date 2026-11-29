// The old DENO_DIR must not be used, so its folder is never created.
try {
  Ende.statSync("deno_cache");
  console.log("deno_cache exists");
} catch {
  console.log("deno_cache absent");
}
