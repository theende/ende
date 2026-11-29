// An extension that would share memory with the app.
export const manifest = { permissions: [] };

export function shared(): Int32Array {
  return new Int32Array(new SharedArrayBuffer(8));
}

export function take(value: unknown): string {
  return typeof value;
}

export function rawPost(): string {
  try {
    postMessage(new SharedArrayBuffer(8));
    return "posted";
  } catch (e) {
    return `${(e as Error).name}: ${(e as Error).message}`;
  }
}
