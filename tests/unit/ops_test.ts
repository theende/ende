// Copyright 2018-2026 the Deno authors. MIT license.

const EXPECTED_OP_COUNT = 39;
// Fewer than the main scope: workers lack the main-thread-only ops, and the
// clipboard ops and the desktop error handler's op are stripped from them
// (see WORKER_EXCLUDED_OPS in 99_main.js).
const EXPECTED_WORKER_OP_COUNT = 18;

function getExposedOpNames(): string[] {
  // @ts-ignore TS doesn't allow to index with symbol
  const core = Deno[Deno.internal].core;
  return Object.keys(core.ops);
}

Deno.test(function checkExposedOps() {
  const opNames = getExposedOpNames();

  if (opNames.length !== EXPECTED_OP_COUNT) {
    throw new Error(
      `Expected ${EXPECTED_OP_COUNT} ops, but got ${opNames.length}:\n${
        opNames.join("\n")
      }`,
    );
  }
});

// Staging a patch writes native code that the next launch runs. Only the
// desktop auto-update module may call these.
const UPDATE_OPS = [
  "op_desktop_apply_patch",
  "op_desktop_verify_ed25519",
];

Deno.test(async function internalOpModulesAreNotImportable() {
  // The auto-update module imports its ops from these; user code must not.
  for (
    const specifier of [
      "ext:core/ops",
      "ext:ende_desktop/auto_update.js",
    ]
  ) {
    let error;
    try {
      await import(specifier);
    } catch (e) {
      error = e;
    }
    if (
      !(error instanceof Error) ||
      !error.message.includes("only allowed from ext:")
    ) {
      throw new Error(
        `${specifier} should be refused by the ext: import check, got: ${error}`,
      );
    }
  }
});

Deno.test(function updateOpsAreNotExposed() {
  const exposed = UPDATE_OPS.filter((op) => getExposedOpNames().includes(op));
  if (exposed.length !== 0) {
    throw new Error(`Update ops should not be exposed: ${exposed.join(", ")}`);
  }
});
Deno.test(function internalCoreHidesInternalOnlyHelpers() {
  // @ts-ignore TS doesn't allow to index with symbol
  const core = Deno[Deno.internal].core;

  for (
    const name of [
      "createLazyLoader",
      "loadExtScript",
      "setPromiseHooks",
      "compileFunction",
    ]
  ) {
    if (name in core) {
      throw new Error(`${name} should not be exposed`);
    }
  }

  for (const name of ["close", "read", "readAll"]) {
    if (typeof core[name] !== "function") {
      throw new Error(`${name} should remain exposed`);
    }
  }
});

Deno.test(async function workerDoesNotExposeImportedOps() {
  const mainOpNames = getExposedOpNames();
  const worker = new Worker(
    `data:application/javascript,${
      encodeURIComponent(`
        // @ts-ignore TS doesn't allow to index with symbol
        const core = Deno[Deno.internal].core;
        postMessage(Object.keys(core.ops));
      `)
    }`,
    { type: "module" },
  );
  let actualOpNames: string[];
  try {
    actualOpNames = await new Promise((resolve, reject) => {
      worker.onmessage = (event) => resolve(event.data);
      worker.onerror = (event) => reject(event.error);
    });
  } finally {
    worker.terminate();
  }
  if (
    actualOpNames.length !== EXPECTED_WORKER_OP_COUNT ||
    actualOpNames.some((opName) => !mainOpNames.includes(opName)) ||
    actualOpNames.some((opName) => UPDATE_OPS.includes(opName))
  ) {
    throw new Error(
      `Unexpected worker ops:\n${actualOpNames.join("\n")}`,
    );
  }
});
