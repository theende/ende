export function attempt(what: string, fn: () => unknown) {
  try {
    console.log(`${what}: allowed: ${fn()}`);
  } catch (err) {
    console.log(`${what}: ${(err as Error).name}`);
  }
}
