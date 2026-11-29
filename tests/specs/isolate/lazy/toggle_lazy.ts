// Turns "lazy" off for ./vendor/lazy/ in ende.json, then saves or compares
// ende.lock: `save` before, `compare` after.
if (Ende.args[0] === "save") {
  Ende.copyFileSync("ende.lock", "ende.lock.before");
  const config = JSON.parse(Ende.readTextFileSync("ende.json"));
  delete config.isolate["./vendor/lazy/"].lazy;
  Ende.writeTextFileSync("ende.json", JSON.stringify(config, null, 2));
} else {
  const same = Ende.readTextFileSync("ende.lock") ===
    Ende.readTextFileSync("ende.lock.before");
  console.log(same ? "ende.lock unchanged" : "ende.lock changed");
}
