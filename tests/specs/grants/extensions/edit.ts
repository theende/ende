// Changes the extension's code, as an edit by someone else would.
const path = "ext/fmt/mod.ts";
Ende.writeTextFileSync(path, Ende.readTextFileSync(path) + "// edited\n");
