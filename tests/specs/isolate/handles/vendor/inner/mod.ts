// A sandbox granted nothing, nested in ../outer.
// deno-lint-ignore-file no-explicit-any
export async function callBack(
  callback: () => Promise<string>,
): Promise<string> {
  return `inner got: ${(await callback()).trim()}`;
}

export function makeReader(): { read(path: string): string } {
  return { read: (path) => Ende.readTextFileSync(path) };
}

// Calls what the outer sandbox hands it, then tries to reach the outer's
// globals through it.
export async function use(handle: any): Promise<string> {
  const called = (await handle.read("data/a.txt")).trim();
  const global = handle.read.constructor("return globalThis")();
  let escaped: string;
  try {
    global.Ende.readTextFileSync("data/a.txt");
    escaped = "escaped";
  } catch (e) {
    escaped = (e as Error).name;
  }
  return `${called} ${escaped}`;
}

export class Box {
  constructor(public content: string) {}

  open(): string {
    return `${this.content} opened inside`;
  }
}

export function keep(_value: unknown): void {}

// deno-lint-ignore no-explicit-any
export function stackOf(map: Map<string, any>): string {
  const error = map.get("e");
  return `inner got: stack=${JSON.stringify(error.stack)} extra=${error.extra}`;
}

// A call whose id is a transferred port, posted to the outer sandbox.
export function badId(): string {
  const { port1 } = new MessageChannel();
  // deno-lint-ignore no-explicit-any
  (globalThis as any).postMessage({ call: 12345, id: port1 }, [port1]);
  return "sent";
}
