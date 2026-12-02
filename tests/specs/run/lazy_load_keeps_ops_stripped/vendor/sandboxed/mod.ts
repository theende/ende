// Runs in a sandbox worker. The helper is inlined: a sandbox may only import
// code from its own folder.
export function opsAddedByLazyLoad(): string[] {
  // deno-lint-ignore no-explicit-any
  const ende = Ende as any;
  const ops = ende[ende.internal].core.ops;
  const before = Object.keys(ops);
  new Response("x");
  return Object.keys(ops).filter((name) => !before.includes(name));
}
