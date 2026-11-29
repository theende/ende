// `ende fmt` rewrote a.ts in place of the old one, keeping its permissions,
// and didn't touch b.ts.
console.log("a.ts:", JSON.stringify(Deno.readTextFileSync("a.ts")));
console.log("mode:", (Deno.statSync("a.ts").mode & 0o777).toString(8));
const before = Deno.readTextFileSync("b.mtime");
console.log(
  "b.ts untouched:",
  `${Deno.statSync("b.ts").mtime.getTime()}` === before,
);
