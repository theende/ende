export function home(): string {
  return typeof Ende.env.get("HOME");
}
