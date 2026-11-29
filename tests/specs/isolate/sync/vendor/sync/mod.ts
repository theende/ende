// A sandbox granted read access to ./data, whose rule is `"sync": true`:
// the app's calls into it block until they return.

export function add(a: number, b: number): number {
  return a + b;
}

// An async function's result is awaited in the sandbox, whose own event
// loop runs while the app waits.
export async function later(text: string): Promise<string> {
  await new Promise((resolve) => setTimeout(resolve, 20));
  return text.toUpperCase();
}

export class Counter {
  #count: number;

  constructor(start: number) {
    this.#count = start;
  }

  static create(start: number): Counter {
    return new Counter(start);
  }

  increment(by = 1): number {
    this.#count += by;
    return this.#count;
  }

  fail(): never {
    throw new RangeError("too far");
  }
}

export function adder(by: number): (n: number) => number {
  return (n) => n + by;
}

export function fail(): never {
  throw new TypeError("sandbox failed");
}

export function read(path: string): string {
  return Ende.readTextFileSync(path).trim();
}

// Calls the app's callback while the app waits for this call.
export async function callNow(callback: () => string): Promise<string> {
  try {
    return `called: ${await callback()}`;
  } catch (e) {
    return `refused: ${(e as Error).name}: ${(e as Error).message}`;
  }
}

// Calls the app's callback after this call returned.
let kept: Promise<string> | undefined;
export function keep(callback: () => string): string {
  kept = new Promise((resolve) => {
    setTimeout(() => {
      Promise.resolve(callback()).then(
        (value) => resolve(`called: ${value}`),
        (e) => resolve(`refused: ${(e as Error).message}`),
      );
    }, 0);
  });
  return "kept";
}

export async function keptResult(): Promise<string> {
  return await kept!;
}

export function size(bytes: Uint8Array): number {
  return bytes.length;
}

export function make(length: number): Uint8Array {
  return new Uint8Array(length).fill(7);
}

export function echo<T>(value: T): T {
  return value;
}

export async function writeRoot(
  root: Ende.Root,
  name: string,
  text: string,
): Promise<string> {
  await root.writeTextFile(name, text);
  return "written";
}

export async function readRoot(root: Ende.Root, name: string): Promise<string> {
  return (await root.readTextFile(name)).trim();
}

export function exit(): never {
  Ende.exit(0);
}

// While the app waits, posts a call whose id is a transferred port.
export function poke(): string {
  const { port1 } = new MessageChannel();
  // deno-lint-ignore no-explicit-any
  (globalThis as any).postMessage({ call: 12345, id: port1 }, [port1]);
  // deno-lint-ignore no-explicit-any
  (globalThis as any).postMessage({ call: 12345, id: NaN });
  return "poked";
}
