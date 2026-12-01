import { readFile } from "extension:@acme/guarded";

console.log(await readFile("data/a.txt"));
try {
  await readFile("data/b.txt");
} catch (e) {
  const error = e as Error;
  console.log(`${error.name}: ${error.message}`);
}
