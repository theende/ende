// A sandbox granted nothing, whose rule is sync, nested in ../outer and
// ../outer_sync.
export function add(a: number, b: number): number {
  return a + b;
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
