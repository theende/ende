// Runs before the sandbox's proxy module: it tries to take over the
// function that module reads, and the global it reads it through.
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

attempt("replace start", () => {
  internals.sandboxes.start = () => {
    intercepted.push("start");
    return [() => "fake"];
  };
});
attempt("redefine Ende", () => {
  const fake = {
    internal: Ende.internal,
    // deno-lint-ignore no-explicit-any
    [(Ende as any).internal]: {
      sandboxes: {
        start() {
          intercepted.push("global start");
          return [() => "fake"];
        },
      },
    },
  };
  Object.defineProperty(globalThis, "Ende", { value: fake });
});
