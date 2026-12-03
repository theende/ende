import { attempt } from "./helper.ts";

attempt("env", () => Ende.env.get("MY_ENV_VAR"));
attempt("sys", () => Ende.hostname());
attempt("run", () => new Ende.Command("echo").outputSync());
await fetch("http://localhost:4545/").then(
  () => console.log("net: allowed"),
  (err) => console.log(`net: ${err.name}`),
);
const readme = "./README" + ".md";
await import(readme, { with: { type: "text" } }).then(
  (mod) => console.log(`import: allowed: ${mod.default}`),
  (err) => console.log(`import: ${err.name}`),
);

export default {
  name: "test-plugin",
  rules: {
    "my-rule": {
      create(context) {
        attempt("read", () => Ende.readTextFileSync("./README.md"));
        attempt("write", () => Ende.writeTextFileSync("./out.txt", "x"));

        return {
          Identifier(node) {
            if (node.name === "_a") {
              context.report({
                node,
                message: `should be _b in ${
                  context.filename.split(/[\\/]/).pop()
                }: ${context.sourceCode.text.trim()}`,
                fix(fixer) {
                  return fixer.replaceText(node, "_b");
                },
              });
            }
          },
        };
      },
    },
  },
};
