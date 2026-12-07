// Makes `fifo/app/link`, a link to the FIFO `fifo/outside/f`, and runs
// `fifo/app/main.js`, which imports the link as text, with no read access:
// the FIFO is outside the project folder (`fifo/app`), so the import must be
// refused before anything opens it (an open would wait for a writer). The
// run is stopped after 20 s if it waits.
Deno.mkdirSync("fifo/app", { recursive: true });
Deno.mkdirSync("fifo/outside");
const made = await new Deno.Command("mkfifo", { args: ["fifo/outside/f"] })
  .output();
if (!made.success) throw new Error("mkfifo failed");
Deno.symlinkSync("../outside/f", "fifo/app/link");
Deno.writeTextFileSync(
  "fifo/app/main.js",
  'import text from "./link" with { type: "text" };\nconsole.log(text);\n',
);
const output = await new Deno.Command(Deno.execPath(), {
  args: ["run", "--no-prompt", "--unstable-raw-imports", "fifo/app/main.js"],
  signal: AbortSignal.timeout(20_000),
}).output();
const stderr = new TextDecoder().decode(output.stderr);
if (output.signal !== null) {
  console.log("waited on the FIFO");
} else if (
  output.code === 1 && stderr.includes("outside the project folder")
) {
  console.log("refused");
} else {
  console.log(`exit ${output.code}: ${stderr}`);
}
