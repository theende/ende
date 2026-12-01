export const manifest = { permissions: { read: true } };

export function readFile(path: string): string {
  return Deno.readTextFileSync(path).trim();
}
