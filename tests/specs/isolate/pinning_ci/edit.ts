// Changes ende.json as a user would: adds a rule, or changes a grant.
const [what] = Ende.args;
const config = JSON.parse(Ende.readTextFileSync("ende.json"));
if (what === "add") {
  config.isolate["./vendor/b/"] = { permissions: [] };
} else if (what === "grant") {
  config.isolate["./vendor/a/"].permissions = ["env"];
}
Ende.writeTextFileSync("ende.json", JSON.stringify(config));
