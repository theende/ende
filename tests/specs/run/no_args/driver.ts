// The broken config is written here, not kept in the repo, so the repo's
// formatter doesn't trip on it.
Ende.mkdirSync("broken_config");
Ende.writeTextFileSync("broken_config/ende.json", '{ "tasks": \n');

for (const cwd of ["no_config", "with_tasks", "broken_config"]) {
  const output = await new Ende.Command(Ende.execPath(), {
    args: ["run"],
    cwd,
    stdout: "piped",
    stderr: "piped",
  }).output();
  const decoder = new TextDecoder();
  console.log(`== ${cwd}: exit code ${output.code}`);
  console.log(`stdout: ${JSON.stringify(decoder.decode(output.stdout))}`);
  console.log(`stderr:\n${decoder.decode(output.stderr)}`);
}
