// A sandbox that may write its own folder and ./packages by its grant.
export function move(from: string, to: string): string {
  Ende.renameSync(from, to);
  return "moved";
}
