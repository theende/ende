// Granted write on ./data, a folder of data.
export function writeData(): string {
  Ende.writeTextFileSync("data/c.txt", "c");
  return "written";
}
