// Disarms a deny rule naming `link`: removes the link ("remove") or renames
// `link2` over it ("retarget"). Then reads the file named by the second
// argument and prints the outcome.
const [how, path] = Deno.args;
if (how === "remove") {
  Deno.removeSync("link");
} else {
  Deno.renameSync("link2", "link");
}
try {
  Deno.readTextFileSync(path);
  console.log("read");
} catch (e) {
  console.log((e as Error).constructor.name);
}
