for (const command of ["./tool", "./other"]) {
  console.log(
    command,
    Ende.permissions.querySync({ name: "run", command }).state,
  );
}
try {
  new Ende.Command("./other").outputSync();
} catch (e) {
  console.log((e as Error).name);
}
