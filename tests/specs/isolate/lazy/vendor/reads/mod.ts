// Reads at load, so a revoke before the first call decides what it sees.
let loaded: string;
try {
  loaded = Ende.readTextFileSync("data/a.txt").trim();
} catch (error) {
  loaded = `${(error as Error).name}`;
}
console.log("reads: at load", loaded);

export function read(path: string): string {
  try {
    return Ende.readTextFileSync(path).trim();
  } catch (error) {
    return `${(error as Error).name}`;
  }
}
