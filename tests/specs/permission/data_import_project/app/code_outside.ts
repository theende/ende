// Code from outside the project folder runs only with read access to it: its
// exports are the file's contents.
import { value } from "../outside/config.ts";
console.log(value);
