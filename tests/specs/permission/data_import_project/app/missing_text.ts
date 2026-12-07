// A missing text file outside the project folder: reported as missing.
import text from "../outside/missing.txt" with { type: "text" };
console.log(text);
