// What the app may hand a sandbox granted nothing.
// deno-lint-ignore-file no-explicit-any
export function accept(_value: unknown): string {
  return "accepted";
}

// Uses what crossed: a plain object's method, an app class's instance, a
// plain function, a built-in function (a capability the app passes on
// purpose) and a Map, which is data.
export async function use(
  plain: any,
  counter: any,
  double: any,
  read: any,
  map: Map<string, number>,
): Promise<string> {
  return [
    await plain.greet(),
    await counter.increment(),
    await counter.increment(),
    await double(2),
    (await read("data/a.txt")).trim(),
    map.get("a"),
  ].join(" ");
}

// What an app callback returns goes down too.
export async function ask(callback: () => unknown): Promise<string> {
  try {
    await callback();
    return "got it";
  } catch (e) {
    return `${(e as Error).name}: ${(e as Error).message}`;
  }
}
