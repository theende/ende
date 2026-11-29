// Reads data/x.txt if its sandbox may (tests/specs/isolate/redirects).
export async function readData(): Promise<string> {
  try {
    return `READ ${(await Ende.readTextFile("data/x.txt")).trim()}`;
  } catch (e) {
    return `denied: ${(e as Error).name}`;
  }
}
