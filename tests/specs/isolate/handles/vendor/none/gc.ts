// Tells when the sandbox drops what it handed out, and drops what it was
// handed.
declare const gc: () => void;

let freed = 0;
const registry = new FinalizationRegistry(() => {
  freed++;
});

export function make(): { ping(): string } {
  const object = { ping: () => "pong" };
  registry.register(object, undefined);
  return object;
}

// How many objects it handed out were freed, after one collection here.
export async function freedHere(): Promise<number> {
  gc();
  await new Promise((resolve) => setTimeout(resolve, 10));
  return freed;
}

let kept: unknown;

export function keep(callback: unknown): void {
  kept = callback;
}

export function drop(): void {
  kept = undefined;
  gc();
}
