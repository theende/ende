// lstats and reads the link named by the first argument, and prints the
// outcome of each.
for (const op of [Deno.lstatSync, Deno.readLinkSync]) {
  try {
    op(Deno.args[0]);
    console.log("read");
  } catch (e) {
    console.log((e as Error).constructor.name);
  }
}
