// Only functions, so any import of it can be lazy.
console.log("lazy: loaded");

export function hello(name: string): string {
  return `hello ${name}`;
}

export async function later(name: string): Promise<string> {
  return await Promise.resolve(`later ${name}`);
}

export const twice = (n: number): number => n * 2;
