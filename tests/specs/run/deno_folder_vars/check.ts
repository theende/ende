// The old DENO_COVERAGE_DIR must not be used, so its folder is never made.
try {
  Ende.statSync("cov_deno");
  console.log("cov_deno exists");
} catch {
  console.log("cov_deno absent");
}
