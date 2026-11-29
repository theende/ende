// An unformatted file readable only by its owner, and a formatted one.
Deno.writeTextFileSync("a.ts", "const   a =  1;\n");
Deno.chmodSync("a.ts", 0o600);
Deno.writeTextFileSync("b.ts", "const b = 1;\n");
const mtime = Deno.statSync("b.ts").mtime.getTime();
Deno.writeTextFileSync("b.mtime", `${mtime}`);
