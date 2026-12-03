// Named on the command line, so it runs although it is outside the project
// folder; what it imports from there doesn't.
console.log("entry ran");
const { value } = await import("./config.ts");
console.log(value);
