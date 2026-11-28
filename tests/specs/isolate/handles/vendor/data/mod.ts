// A sandbox granted read access to ./data only.
export function reader(): (path: string) => string {
  return (path) => Ende.readTextFileSync(path);
}
