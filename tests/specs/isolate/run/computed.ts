// The specifier is computed, so the graph doesn't hold the module.
const path = ["./vendor", "pkg", "a.ts"].join("/");
const { fromA } = await import(path);
const result = fromA();
console.log("sandboxed:", result instanceof Promise, await result);
