// Imports `specifier` at run time and reads through it
// (tests/specs/isolate/redirects).
export async function dyn(specifier: string): Promise<string> {
  const module = await import(specifier);
  return await module.readData();
}
