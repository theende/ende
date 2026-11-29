// `ende fmt` wrote these in place: the hard link still shares the change,
// and the file in the read-only folder was formatted.
console.log("b.ts:", JSON.stringify(Deno.readTextFileSync("b.ts")));
console.log("ro/c.ts:", JSON.stringify(Deno.readTextFileSync("ro/c.ts")));
Deno.chmodSync("ro", 0o755);
