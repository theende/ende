import inside from "./data.txt" with { type: "text" };
import outside from "../outside/secret.txt" with { type: "text" };
import { code } from "../outside/code.ts";
console.log(inside.trim(), "/", outside.trim(), "/", code);
