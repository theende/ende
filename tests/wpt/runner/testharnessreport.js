// Copyright 2018-2026 the Deno authors. MIT license.

// Some WPTs change prototypes in the global object's prototype chain, which
// breaks the runtime's own event dispatch and brand checks. The global
// object's own prototype can't be changed (Ende only.), but the interface
// prototype objects in its chain can, so each test's changes are undone.
const globalPrototypeChain = [];
for (
  let object = Object.getPrototypeOf(globalThis);
  object !== null;
  object = Object.getPrototypeOf(object)
) {
  globalPrototypeChain.push([object, Object.getPrototypeOf(object)]);
}

window.add_result_callback(({ message, name, stack, status }) => {
  for (const [object, prototype] of globalPrototypeChain) {
    Object.setPrototypeOf(object, prototype);
  }
  const data = new TextEncoder().encode(
    `${JSON.stringify({ name, status, message, stack })}\n`,
  );
  let bytesWritten = 0;
  while (bytesWritten < data.byteLength) {
    bytesWritten += Deno.stderr.writeSync(data.subarray(bytesWritten));
  }
});

window.add_completion_callback((_tests, harnessStatus) => {
  const data = new TextEncoder().encode(
    `#$#$#${JSON.stringify(harnessStatus)}\n`,
  );
  let bytesWritten = 0;
  while (bytesWritten < data.byteLength) {
    bytesWritten += Deno.stderr.writeSync(data.subarray(bytesWritten));
  }

  Deno.exit(harnessStatus.status === 0 ? 0 : 1);
});
