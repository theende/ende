// Memory a sandbox would share with the app, or with another sandbox
// through the app: refused every way.
export function shared(): Int32Array {
  return new Int32Array(new SharedArrayBuffer(8));
}

export function size(value: unknown): string {
  return typeof value;
}

// Its own postMessage refuses too, under whatever name.
export function rawPost(): string[] {
  const refused = [];
  for (
    const value of [
      new SharedArrayBuffer(8),
      { deep: [new Uint8Array(new SharedArrayBuffer(8))] },
      new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }),
    ]
  ) {
    try {
      postMessage(value);
      refused.push("posted");
    } catch (e) {
      refused.push(`${(e as Error).name}: ${(e as Error).message}`);
    }
  }
  return refused;
}

// Within the sandbox, it is still memory like any other.
export function local(): number {
  const view = new Int32Array(new SharedArrayBuffer(8));
  const copy = structuredClone(view);
  copy[0] = 5;
  return view[0];
}
