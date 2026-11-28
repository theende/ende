// Errors crossing both ways.
// deno-lint-ignore-file no-explicit-any
const fromApp = (stack: unknown) => String(stack).includes("error_paths");

// An error the app's callback throws, and one the app passes as data,
// arrive with their name, message and cause only.
export async function catchFrom(callback: () => unknown): Promise<string> {
  try {
    await callback();
    return "no error";
  } catch (e: any) {
    return [
      e.name,
      e.message,
      e instanceof RangeError,
      fromApp(e.stack),
      e.secret,
      e.cause?.name,
      e.cause?.message,
      fromApp(e.cause?.stack),
    ].join(" ");
  }
}

export function inspect(error: any): string {
  return `${error.name} ${error.message} ${fromApp(error.stack)}`;
}

// One the sandbox throws keeps its stack on its way up.
export function fail(): never {
  throw new Error("sandbox failed");
}
