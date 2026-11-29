// The real config lives in another folder, readable only by its owner, and
// ende.json is a symlink to it.
Deno.mkdirSync("real");
Deno.writeTextFileSync("real/ende.json", "{}\n");
Deno.chmodSync("real/ende.json", 0o600);
Deno.symlinkSync("real/ende.json", "ende.json");
