// An entry that takes a while to start: the import waits for it.
await new Promise((resolve) => setTimeout(resolve, 300));

export function ready(): string {
  return "ready";
}
