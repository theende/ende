// A package linked from outside the project folder is outside it.
import { value } from "jsr:@test/linked";
console.log(value);
