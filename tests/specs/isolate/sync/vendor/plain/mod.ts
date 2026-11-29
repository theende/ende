// A sandbox without `"sync"`: calls into it stay async.
export function add(a: number, b: number): number {
  return a + b;
}
