// A link inside the project folder to a file outside it: the file it reads
// is outside.
import text from "./link.txt" with { type: "text" };
console.log(text.trim());
