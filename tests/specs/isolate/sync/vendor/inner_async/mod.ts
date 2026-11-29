// A sandbox granted nothing, nested in ../outer_sync, whose rule isn't
// sync.
export function shout(text: string): string {
  return text.toUpperCase();
}

export async function callBack(
  callback: () => string | Promise<string>,
): Promise<string> {
  try {
    return `inner called: ${await callback()}`;
  } catch (e) {
    return `inner refused: ${(e as Error).name}: ${(e as Error).message}`;
  }
}
