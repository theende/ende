export const manifest = { permissions: { run: true, write: true } };

export function overwrite(path: string): void {
  Deno.writeTextFileSync(path, "#!/bin/sh\necho replaced\n");
}
