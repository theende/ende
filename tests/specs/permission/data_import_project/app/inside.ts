// Data imports from inside the project folder need no flags.
import text from "./data.txt" with { type: "text" };
import json from "./data.json" with { type: "json" };
import bytes from "./data.txt" with { type: "bytes" };

const literal = await import("./data.txt", { with: { type: "text" } });
console.log(text.trim(), json.inside, bytes.length, literal.default.trim());
