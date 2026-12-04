Deno.mkdirSync("d/secret", { recursive: true });
Deno.mkdirSync("d/x/a", { recursive: true });
Deno.mkdirSync("d/hold_link");
Deno.writeTextFileSync("d/secret/f", "SECRET");
Deno.writeTextFileSync("d/x/a/f", "public");
Deno.symlinkSync("../secret", "d/hold_link/a");
