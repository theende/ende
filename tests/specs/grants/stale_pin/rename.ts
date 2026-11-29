// Declares the extension under another name, so the lockfile's pin for the
// first one is stale.
const config = Ende.readTextFileSync("ende.json");
Ende.writeTextFileSync("ende.json", config.replace("@acme/fmt", "@acme/other"));
