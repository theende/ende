// Type-checks against the emitted declarations, so their specifiers have to
// resolve.
import type { made, other, selfTyped } from "../dist/indirect.d.ts";

const value: number = (null as unknown as typeof made).method();
const object: object = null as unknown as typeof other;
const selfTypedValue: number = (null as unknown as typeof selfTyped).method();
console.log(value, object, selfTypedValue);
