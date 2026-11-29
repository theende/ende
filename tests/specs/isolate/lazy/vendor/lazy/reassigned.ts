// deno-lint-ignore-file no-func-assign
// Functions as the source shows them; each is something else by the time the
// sandbox has loaded.
export function toClass(): void {}
export function toObject(): void {}
export function toNumber(): void {}

// @ts-ignore reassigned on purpose
toClass = class {};
// @ts-ignore reassigned on purpose
toObject = { method() {} };
// @ts-ignore reassigned on purpose
toNumber = 42;
