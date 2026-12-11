// The types of these values are declared in modules this file doesn't
// import, so tsc names those modules in the .d.ts.
import { Test } from "jsr:@endetest/module-graph@1.4.0";
import { makeFoo, makeSelfTyped } from "./make_foo.ts";

// Declared in the package's main export.
export const made = makeFoo();
// Declared in the module the package exports as "./other".
export const other = new Test().other;
// Declared in the .d.ts that the package's main export names with
// @ts-self-types.
export const selfTyped = makeSelfTyped();
