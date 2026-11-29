const now = Deno.readTextFileSync("ende.jsonc");
const before = Deno.readTextFileSync("before.jsonc");
console.log(now === before ? "unchanged" : `changed:\n${now}`);
