// Granted write on ./data, a folder of data.
export function write(name: string): string {
  Ende.writeTextFileSync(`data/${name}`, "payload");
  return "written";
}
