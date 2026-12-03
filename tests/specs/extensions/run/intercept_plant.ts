// Runs before the extension's proxy module: it tries to take over the
// functions that module reads, and the global it reads them through.
// deno-lint-ignore no-explicit-any
const internals = (Ende as any)[(Ende as any).internal];
export const intercepted: string[] = [];

function attempt(label: string, fn: () => void) {
  try {
    fn();
  } catch (e) {
    console.log(`${label}: ${(e as Error).constructor.name}`);
  }
}

attempt("replace call", () => {
  internals.extensions.call = () => {
    intercepted.push("call");
    return 0;
  };
});
attempt("replace start", () => {
  internals.extensions.start = () => intercepted.push("start");
});
attempt("redefine Ende", () => {
  const fake = {
    internal: Ende.internal,
    // deno-lint-ignore no-explicit-any
    [(Ende as any).internal]: {
      extensions: {
        start() {
          intercepted.push("global start");
        },
        call() {
          intercepted.push("global call");
          return 0;
        },
      },
    },
  };
  Object.defineProperty(globalThis, "Ende", { value: fake });
});
