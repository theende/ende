// Watches `watched` recursively while `watched/secret` is denied (or, with
// the `revoke` argument, its read access revoked once the watch is open, which
// leaves only `watched/public` readable), and keeps
// writing a file into `watched/secret` and then one into `watched/public`.
// File system events arrive late and in batches, so the test waits for the
// third public file to be reported rather than for an exact sequence: by
// then the secret writes made before it would have been reported too.
Deno.mkdirSync("watched/secret", { recursive: true });
Deno.mkdirSync("watched/public", { recursive: true });

const watcher = Deno.watchFs("watched", { recursive: true });
if (Deno.args[0] === "revoke") {
  await Deno.permissions.revoke({ name: "read", path: "watched/secret" });
}
const refused: string[] = [];
let n = 0;
const writer = setInterval(() => {
  n++;
  Deno.writeTextFileSync(`watched/secret/s${n}.txt`, "secret");
  Deno.writeTextFileSync(`watched/public/p${n}.txt`, "public");
}, 200);
const timeout = setTimeout(() => {
  console.log("timed out waiting for the public event");
  watcher.close();
}, 60_000);

for await (const event of watcher) {
  refused.push(...event.paths.filter((path) => path.includes("secret")));
  const publicFiles = event.paths.map((path) => /p(\d+)\.txt$/.exec(path));
  if (publicFiles.some((match) => match && Number(match[1]) >= 3)) {
    console.log("public event seen");
    break;
  }
}
clearInterval(writer);
clearTimeout(timeout);
console.log("refused paths reported:", refused.length);
if (refused.length > 0) console.log(refused);
