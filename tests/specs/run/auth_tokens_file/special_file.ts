// Puts something other than a private regular file at
// config/ende/auth_tokens: "fifo", "dir", or "symlink" (to a private file
// elsewhere, as dotfile managers make).
const [kind] = Ende.args;
Ende.mkdirSync("config/ende", { recursive: true });
const path = "config/ende/auth_tokens";
if (kind === "fifo") {
  new Ende.Command("mkfifo", { args: [path] }).outputSync();
} else if (kind === "dir") {
  Ende.mkdirSync(path);
} else if (kind === "symlink") {
  Ende.writeTextFileSync("dotfiles_tokens", "abcdef123456789@localhost:4551\n");
  Ende.chmodSync("dotfiles_tokens", 0o600);
  Ende.symlinkSync(`${Ende.cwd()}/dotfiles_tokens`, path);
}
