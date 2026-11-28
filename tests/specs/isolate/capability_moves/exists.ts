export function exists(path: string): boolean {
  try {
    Ende.statSync(path);
    return true;
  } catch {
    return false;
  }
}
