// Granted write on its own folder, which holds its own code.
export function writeOwn(): string {
  Ende.writeTextFileSync("vendor/own/state.txt", "state");
  return "written";
}
