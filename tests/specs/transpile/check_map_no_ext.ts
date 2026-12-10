const m = JSON.parse(Deno.readTextFileSync("out.map"));
// The map of an output without an extension is <name>.map, and the output
// links to it.
console.log(m.file);
console.log(Deno.readTextFileSync("out").trimEnd().split("\n").at(-1));
