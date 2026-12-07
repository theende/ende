// `ende test --coverage=DIR` hands the directory to the programs the tests
// start, so their coverage lands in the same place.
Deno.test("a spawned process gets the coverage directory", async () => {
  const own = Deno.env.get("ENDE_COVERAGE_DIR");
  if (!own || !own.endsWith("cov")) {
    throw new Error(`unexpected ENDE_COVERAGE_DIR in the test: ${own}`);
  }
  const { stdout } = await new Deno.Command(Deno.execPath(), {
    args: ["eval", "console.log(Deno.env.get('ENDE_COVERAGE_DIR'))"],
  }).output();
  const child = new TextDecoder().decode(stdout).trim();
  if (child !== own) {
    throw new Error(`child saw ${child}, expected ${own}`);
  }
});
