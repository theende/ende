// A sync sandbox that imports a sync one and an async one.
import { add, callBack as syncCallBack } from "../inner_sync/mod.ts";
import { callBack as asyncCallBack, shout } from "../inner_async/mod.ts";

export function viaInnerSync(n: number): number {
  return add(n, n);
}

export async function viaInnerAsync(text: string): Promise<string> {
  return await shout(text);
}

// The app's callback, handed on to the sync inner sandbox while this one
// waits for it.
export function relayToInnerSync(callback: () => string): string {
  return syncCallBack(callback);
}

// The app's callback, handed on to the async inner sandbox while the app
// waits for this call.
export async function relayToInnerAsync(
  callback: () => string,
): Promise<string> {
  return await asyncCallBack(callback);
}

// This sandbox's own function, handed to the sync inner sandbox while this
// one waits for it.
export function ownToInnerSync(): string {
  return syncCallBack(() => "outer");
}
