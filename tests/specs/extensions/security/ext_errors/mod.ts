export const manifest = { permissions: [] };
function named(name: string): Error {
  const error = new Error(`named ${name}`);
  error.name = name;
  return error;
}
export function hasOwn(): never {
  throw named("hasOwnProperty");
}
export function ctor(): never {
  throw named("constructor");
}
export function proto(): never {
  throw named("__proto__");
}

// Answers its own pending call by hand, with a malformed error, as a
// hostile extension could.
let pending: unknown;
addEventListener("message", (event) => {
  pending = (event as MessageEvent).data?.id;
});
export async function forged(shape: number): Promise<string> {
  await new Promise((resolve) => setTimeout(resolve, 0));
  const errors = [
    { name: "x", message: { toString: 1 } },
    { name: { toString: 1 }, message: "m", stack: {} },
    null,
  ];
  postMessage({ id: pending, ok: false, error: errors[shape] });
  return "the real reply, dropped";
}
