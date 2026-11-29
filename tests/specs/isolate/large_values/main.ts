import {
  callDeep,
  callMethod,
  echo,
  makeBig,
  sumIds,
} from "./vendor/big/mod.ts";

const N = 5000;

class Tally {
  n = 0;
  add(k: number): number {
    this.n += k;
    return this.n;
  }
}

const big = {
  items: Array.from({ length: N }, (_, i) => ({
    id: i,
    tags: ["a", "b"],
    meta: {
      deep: {} as { fn?: (x: number) => string },
      tally: undefined as Tally | undefined,
    },
  })),
};

// Plain data crosses as it always did.
console.log(await sumIds(big));
const plain = await echo(big);
console.log(
  plain.items.length,
  plain.items[N - 1].id,
  plain.items[N - 1].tags.join(),
);

// A function deep in the last item still crosses, and runs in the app.
big.items[N - 1].meta.deep.fn = (x: number) => `app fn ${x}`;
console.log(await callDeep(big));

// So does an instance with methods, in the middle.
big.items[N / 2].meta.tally = new Tally();
console.log(await callMethod(big));
console.log(big.items[N / 2].meta.tally!.n);

// And the other way: what the sandbox returns.
const made = await makeBig();
console.log(made.items.length, made.items[N - 1].id);
console.log(await made.items[N - 1].meta.deep.fn!(2));
console.log(await (made.items[N / 2].meta.tally as any).add(5));

// Echoed back, the functions are still the sandbox's and the app's.
const back = await echo(big);
console.log(back.items.length, await back.items[N - 1].meta.deep.fn!(9));
