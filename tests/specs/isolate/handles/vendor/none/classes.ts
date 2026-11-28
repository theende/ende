// Classes and objects with methods cross as handles.
export class Counter {
  static #created = 0;
  #count: number;

  constructor(start: number) {
    this.#count = start;
    Counter.#created++;
  }

  static create(start: number): Counter {
    return new Counter(start);
  }

  static created(): number {
    return Counter.#created;
  }

  increment(by = 1): number {
    this.#count += by;
    return this.#count;
  }

  // Getters are left out of a handle.
  get value(): number {
    return this.#count;
  }

  self(): Counter {
    return this;
  }

  fail(): never {
    throw new RangeError("too far");
  }
}

export function makeCounter(start: number): Counter {
  return new Counter(start);
}

// A plain object's data is copied, and its methods run on the original.
export function makeTally() {
  return {
    label: "tally",
    count: 0,
    add(n: number): number {
      this.count += n;
      return this.count;
    },
  };
}

// `then` is never a method of a handle, so a handle is never awaited by
// mistake. A call that resolves to a thenable resolves where it lives, as
// an async function's result does.
export class Thenable {
  then(resolve: (value: string) => void) {
    resolve("resolved in the sandbox");
  }

  ping(): string {
    return "pong";
  }
}

export function wrapped(): { thenable: Thenable } {
  return { thenable: new Thenable() };
}
