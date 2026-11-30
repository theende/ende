import "http://localhost:4551/run/001_hello.js";

const { stdout } = new Ende.Command("env", { stdout: "piped" }).outputSync();
const childEnv = new TextDecoder().decode(stdout);
console.log("file token in child:", childEnv.includes("abcdef123456789"));
console.log(
  "file token in Ende.env:",
  JSON.stringify(Ende.env.toObject()).includes("abcdef123456789"),
);
console.log(
  "ENDE_AUTH_TOKENS in child:",
  childEnv.includes("ENDE_AUTH_TOKENS=othertoken@example.com"),
);
