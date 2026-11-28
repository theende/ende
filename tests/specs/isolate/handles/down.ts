// deno-lint-ignore-file no-explicit-any
import { accept, ask, use } from "./vendor/none/down.ts";

// Into a sandbox, only the app's own code crosses as a handle: anything
// built in, or of Ende's own code, is refused at the call, naming where it
// is in the arguments.
class Emitter extends EventTarget {}
class Registry extends Map {}
class Holder {
  read: unknown = Ende.readTextFile;
}
const file = Ende.openSync("secret.txt");
const withMethod = new Map();
(withMethod as any).describe = () => "map";
const bytes = new Uint8Array(2);
(bytes as any).describe = () => "bytes";
const refused: [string, () => Promise<string>][] = [
  ["Ende", () => accept(Ende)],
  ["globalThis", () => accept(globalThis)],
  ["an FsFile", () => accept({ file })],
  ["a class extending EventTarget", () => accept([1, new Emitter()])],
  ["a class extending Map", () => accept(new Registry())],
  ["a Map with a method", () => accept(withMethod)],
  ["a Uint8Array with a method", () => accept(bytes)],
  ["a Request", () => accept({ request: new Request("https://example.com") })],
  ["Ende.readTextFile as a method", () => accept(new Holder())],
];
for (const [what, call] of refused) {
  try {
    console.log(what, await call());
  } catch (e) {
    console.log(`${what}: ${(e as Error).name}: ${(e as Error).message}`);
  }
}
// So does what an app callback returns.
console.log("result:", await ask(() => ({ file })));
file.close();

// A plain object with methods, an instance of an app class and a function
// still cross, and so does plain data.
class Counter {
  #count = 0;
  increment(): number {
    return ++this.#count;
  }
}
console.log(
  await use(
    {
      name: "plain",
      greet() {
        return `hi ${this.name}`;
      },
    },
    new Counter(),
    (n: number) => n * 2,
    Ende.readTextFile,
    new Map([["a", 1]]),
  ),
);
