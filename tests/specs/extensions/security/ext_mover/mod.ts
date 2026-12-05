export const manifest = { permissions: { read: true, write: true } };

function attempt(label: string, call: () => void): string {
  try {
    call();
    return `${label}: ok`;
  } catch (e) {
    return `${label}: ${(e as Error).name}`;
  }
}

// Swaps the folder holding its inner grant's name for one holding a link
// the app made to a file outside its grants.
export function swap(): string[] {
  return [
    attempt(
      "rename nest/sub nest/old",
      () => Deno.renameSync("nest/sub", "nest/old"),
    ),
    attempt(
      "rename nest/staging nest/sub",
      () => Deno.renameSync("nest/staging", "nest/sub"),
    ),
    attempt(
      "write nest/sub/linked",
      () => Deno.writeTextFileSync("nest/sub/linked", "moved"),
    ),
  ];
}
