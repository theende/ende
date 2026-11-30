const output = new Deno.Command(Deno.execPath(), {
  args: ["publish"],
  clearEnv: true,
  env: {
    "GITHUB_ACTIONS": "true",
    // (Ende only.) Still the test's own folders, not the user's real cache,
    // data and config (auth_tokens) folders.
    "ENDE_DIR": Deno.env.get("ENDE_DIR")!,
    "XDG_CONFIG_HOME": Deno.env.get("XDG_CONFIG_HOME")!,
    "XDG_DATA_HOME": Deno.env.get("XDG_DATA_HOME")!,
  },
  stdout: "inherit",
  stderr: "inherit",
}).outputSync();
Deno.exit(output.code);
