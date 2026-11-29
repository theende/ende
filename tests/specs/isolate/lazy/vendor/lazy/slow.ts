// A load that takes a while, so first calls overlap with it.
console.log("slow: loaded");
await new Promise((resolve) => setTimeout(resolve, 150));

export function one(): number {
  return 1;
}

export function two(): number {
  return 2;
}
