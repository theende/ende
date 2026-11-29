// a.ts has a second hard link, b.ts; ro/c.ts is in a folder that can't be
// written, though the file itself can.
Deno.writeTextFileSync("a.ts", "const   a =  1;\n");
Deno.linkSync("a.ts", "b.ts");
Deno.mkdirSync("ro");
Deno.writeTextFileSync("ro/c.ts", "const   c =  1;\n");
Deno.chmodSync("ro", 0o555);
