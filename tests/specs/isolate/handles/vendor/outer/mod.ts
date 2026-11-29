// A sandbox granted read access to ./data, importing ../inner.
import {
  badId,
  callBack,
  keep,
  makeReader,
  stackOf,
  use,
} from "../inner/mod.ts";

// The inner sandbox's class, passed on as it is.
export { Box } from "../inner/mod.ts";

// Hands the app's callback on to the inner sandbox.
export function relay(callback: () => Promise<string>): Promise<string> {
  return callBack(callback);
}

// Returns the inner sandbox's object to the app.
export function innerReader(): Promise<{ read(path: string): string }> {
  return makeReader();
}

// Hands the inner sandbox an object of its own, which reads with the outer
// sandbox's grant.
export function delegate(): Promise<string> {
  return use({ read: (path: string) => Ende.readTextFileSync(path) });
}

// Can't hand the inner sandbox an object of Ende's own code.
export async function passFile(): Promise<string> {
  const file = Ende.openSync("data/a.txt");
  try {
    await keep({ file });
    return "passed";
  } catch (e) {
    return (e as Error).message;
  } finally {
    file.close();
  }
}

// An error in a Map it hands the inner sandbox loses its stack too.
export function errorInAMap(): Promise<string> {
  // deno-lint-ignore no-explicit-any
  const error: any = new Error("outer secret");
  error.extra = "extra";
  return stackOf(new Map([["e", error]]));
}

// The inner sandbox posts a call whose id is a port; this worker carries on.
export async function pokeInner(): Promise<string> {
  const sent = await badId();
  await new Promise((resolve) => setTimeout(resolve, 100));
  return `outer alive after inner: ${sent}`;
}
