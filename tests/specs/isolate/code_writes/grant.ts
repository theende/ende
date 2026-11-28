import { copy, create, rename, tempFile, write } from "./vendor/granted/mod.ts";
import { show } from "./show.ts";

// By a write grant on a folder of data, the same.
await show("write x.txt", () => write("data2/x.txt"));
await show("write x.js", () => write("data2/x.js"));
await show("write X.JS", () => write("data2/X.JS"));
await show("rename x.txt to x.js", () => rename("data2/x.txt", "data2/x.js"));
await show("copy x.txt to y.mjs", () => copy("data2/x.txt", "data2/y.mjs"));
await show("open z.cjs to create it", () => create("data2/z.cjs"));
await show("temp file ending .ts", () => tempFile(".ts"));
await show("temp file ending .txt", () => tempFile(".txt"));
// Its own folder still takes code.
await show("write its own gen.js", () => write("vendor/granted/gen.js"));
