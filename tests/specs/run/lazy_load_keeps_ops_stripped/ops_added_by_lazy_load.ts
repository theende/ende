// Reads key names only: no op is called.
export function opsAddedByLazyLoad(): string[] {
  // deno-lint-ignore no-explicit-any
  const ende = Ende as any;
  const ops = ende[ende.internal].core.ops;
  const before = Object.keys(ops);
  new Response("x");
  return Object.keys(ops).filter((name) => !before.includes(name));
}

export function report(where: string, added: string[]) {
  console.log(where, added.length === 0 ? "unchanged" : added.join(", "));
}
