const N = 5000;

class Tally {
  n = 0;
  add(k: number): number {
    this.n += k;
    return this.n;
  }
}

// Only data: the sandbox sees every item.
export function sumIds(value: { items: { id: number }[] }): number {
  let sum = 0;
  for (const item of value.items) sum += item.id;
  return sum;
}

// Calls the function the app put deep inside, in the very last item.
export async function callDeep(value: any): Promise<string> {
  return await value.items[N - 1].meta.deep.fn(7);
}

// Calls a method of an instance the app put deep inside, in the middle.
export async function callMethod(value: any): Promise<number> {
  const tally = value.items[N / 2].meta.tally;
  await tally.add(2);
  return await tally.add(3);
}

// A large value with a function in its last item and an instance in the
// middle, for the app to call.
export function makeBig() {
  const items = Array.from({ length: N }, (_, i) => ({
    id: i,
    tags: ["a", "b"],
    meta: {
      deep: {} as { fn?: (x: number) => string },
      tally: undefined as Tally | undefined,
    },
  }));
  items[N - 1].meta.deep.fn = (x: number) => `sandbox fn ${x}`;
  items[N / 2].meta.tally = new Tally();
  return { items };
}

export function echo<T>(value: T): T {
  return value;
}
