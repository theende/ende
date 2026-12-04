// Renaming a denied path itself is refused too: its contents could be read
// at the new place. Through the namespace and through a writable root.
function report(label: string, e: unknown) {
  console.log(`${label}: ${(e as Error).name}`);
}

const root = Deno.openRootSync(".", { write: true });
const attempts: [string, () => unknown][] = [
  ["renameSync", () => Deno.renameSync("parent/denied", "moved")],
  ["rename", () => Deno.rename("parent/denied", "moved")],
  ["Root.renameSync", () => root.renameSync("parent/denied", "moved")],
  ["Root.rename", () => root.rename("parent/denied", "moved")],
];
for (const [label, attempt] of attempts) {
  try {
    await attempt();
    console.log(`${label}: UNEXPECTED OK`);
  } catch (e) {
    report(label, e);
  }
}
console.log(
  "parent holds:",
  [...Deno.readDirSync("parent")].map((e) => e.name).sort().join(", "),
);
