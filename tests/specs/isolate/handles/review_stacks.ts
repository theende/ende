// deno-lint-ignore-file no-explicit-any
import { returnedGetter, takeArgs, thrownMap } from "./vendor/none/review.ts";
import { errorInAMap } from "./vendor/outer/mod.ts";

// Going down, an error keeps only its name, message and cause wherever it
// is: in a Map or Set, a Map value's cause, behind a getter, thrown inside
// a Map, in what a callback returns, and from an outer sandbox to an inner
// one.
function appError() {
  const e: any = new Error("app secret message");
  e.extra = "extra-prop";
  return e;
}
const withCause = new Error("outer", { cause: appError() });
console.log(
  await takeArgs(
    appError(),
    new Map<string, any>([["e", appError()], ["c", withCause]]),
    new Set([appError()]),
    {
      get e() {
        return appError();
      },
    },
  ),
);
console.log(
  await thrownMap(() => {
    throw new Map([["e", appError()]]);
  }),
);
console.log(
  await returnedGetter(() => ({
    get e() {
      return appError();
    },
  })),
);
console.log(await errorInAMap());
