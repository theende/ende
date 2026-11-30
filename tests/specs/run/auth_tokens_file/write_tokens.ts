// Writes config/ende/auth_tokens with the given mode (octal) and entries,
// one per line, after a comment and a blank line.
const [mode, ...entries] = Ende.args;
Ende.mkdirSync("config/ende", { recursive: true });
const path = "config/ende/auth_tokens";
Ende.writeTextFileSync(path, `# tokens\n\n${entries.join("\n")}\n`);
Ende.chmodSync(path, parseInt(mode, 8));
