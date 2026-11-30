export function home(): string | undefined {
  return Ende.env.get("HOME");
}
