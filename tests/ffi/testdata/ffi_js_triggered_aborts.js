// Copyright 2018-2026 the Deno authors. MIT license.
// deno-lint-ignore-file

// Regression cases for JS-triggerable aborts in ext/ffi. Ende builds with
// panic=abort, so each of these used to kill the process. Each case runs in
// its own process: `ffi_js_triggered_aborts.js <case>`.

const targetDir = Deno.execPath().replace(/[^\/\\]+$/, "");
const [libPrefix, libSuffix] = {
  darwin: ["lib", "dylib"],
  linux: ["lib", "so"],
  windows: ["", "dll"],
}[Deno.build.os];
const libPath = `${targetDir}/${libPrefix}test_ffi.${libSuffix}`;

const NUMERIC = [
  "i8",
  "u8",
  "i16",
  "u16",
  "i32",
  "u32",
  "i64",
  "u64",
  "usize",
  "isize",
  "f32",
  "f64",
];
const STRUCT = { struct: ["u32", "u32"] };

function assertThrowsSync(fn, ErrorClass, message) {
  try {
    fn();
  } catch (error) {
    if (!(error instanceof ErrorClass)) {
      throw new Error(`expected ${ErrorClass.name}, got ${error}`);
    }
    if (message && !String(error.message).includes(message)) {
      throw new Error(`expected message ${message}, got ${error.message}`);
    }
    return;
  }
  throw new Error("expected an error to be thrown");
}

async function assertRejectsAsync(fn, ErrorClass, message) {
  try {
    await fn();
  } catch (error) {
    if (!(error instanceof ErrorClass)) {
      throw new Error(`expected ${ErrorClass.name}, got ${error}`);
    }
    if (message && !String(error.message).includes(message)) {
      throw new Error(`expected message ${message}, got ${error.message}`);
    }
    return;
  }
  throw new Error("expected a rejection");
}

// Calls an UnsafeCallback with `result` type through an UnsafeFnPointer.
function callThroughPointer(result, callback) {
  const definition = { parameters: [], result };
  const cb = new Deno.UnsafeCallback(definition, callback);
  try {
    return new Deno.UnsafeFnPointer(cb.pointer, definition).call();
  } finally {
    cb.close();
  }
}

const cases = {};

// Finding 1: a throwing callback with a result type the zeroing match missed.
for (const type of ["usize", "isize", STRUCT]) {
  const name = typeof type === "string" ? type : "struct";
  cases[`callback_throws_${name}`] = () =>
    assertThrowsSync(
      () =>
        callThroughPointer(type, () => {
          throw new Error("boom");
        }),
      Error,
      "boom",
    );
}

// Finding 2: results that cannot be converted.
for (const type of NUMERIC) {
  cases[`callback_returns_symbol_${type}`] = () =>
    assertThrowsSync(
      () => callThroughPointer(type, () => Symbol("nope")),
      TypeError,
    );
  cases[`callback_returns_throwing_valueof_${type}`] = () =>
    assertThrowsSync(
      () =>
        callThroughPointer(type, () => ({
          valueOf() {
            throw new Error("valueOf boom");
          },
        })),
      Error,
      "valueOf boom",
    );
}
for (
  const [label, value] of [
    ["number", 1],
    ["string", "text"],
    ["object", {}],
    ["null", null],
    ["undefined", undefined],
  ]
) {
  cases[`callback_returns_nonbuffer_struct_${label}`] = () =>
    assertThrowsSync(
      () => callThroughPointer(STRUCT, () => value),
      TypeError,
    );
}
for (
  const [label, make] of [
    ["arraybuffer", () => new ArrayBuffer(0)],
    ["view", () => new Uint8Array(0)],
  ]
) {
  cases[`callback_returns_empty_${label}_struct`] = () => {
    const out = callThroughPointer(STRUCT, make);
    if (out.length !== 8 || out.some((byte) => byte !== 0)) {
      throw new Error(`expected 8 zero bytes, got ${out}`);
    }
  };
}

// Finding 3: void is not a parameter type.
cases.void_parameter_dlopen = () =>
  assertThrowsSync(
    () => {
      const lib = Deno.dlopen(libPath, {
        add_u32: { parameters: ["void"], result: "u32" },
      });
      lib.symbols.add_u32(undefined);
    },
    TypeError,
    "void",
  );
cases.void_parameter_dlopen_nonblocking = () =>
  assertThrowsSync(
    () => {
      const lib = Deno.dlopen(libPath, {
        add_u32: { parameters: ["void"], result: "u32", nonblocking: true },
      });
      lib.symbols.add_u32(undefined);
    },
    TypeError,
    "void",
  );
cases.void_parameter_callback = () =>
  assertThrowsSync(
    () => {
      const cb = new Deno.UnsafeCallback(
        { parameters: ["void"], result: "void" },
        () => {},
      );
      new Deno.UnsafeFnPointer(cb.pointer, {
        parameters: ["void"],
        result: "void",
      }).call(undefined);
    },
    TypeError,
    "void",
  );
cases.void_parameter_fn_pointer = () => {
  const lib = Deno.dlopen(libPath, {
    get_add_u32_ptr: { parameters: [], result: "pointer" },
  });
  const pointer = lib.symbols.get_add_u32_ptr();
  assertThrowsSync(
    () =>
      new Deno.UnsafeFnPointer(pointer, {
        parameters: ["void"],
        result: "u32",
      }).call(undefined),
    TypeError,
    "void",
  );
};

cases.void_field_in_struct_parameter = () =>
  assertThrowsSync(
    () =>
      Deno.dlopen(libPath, {
        add_u32: { parameters: [{ struct: ["u32", "void"] }], result: "u32" },
      }),
    TypeError,
    "void",
  );
cases.void_field_in_struct_result = () =>
  assertThrowsSync(
    () =>
      Deno.dlopen(libPath, {
        add_u32: { parameters: [], result: { struct: ["void"] } },
      }),
    TypeError,
    "void",
  );

// Finding 4: fewer arguments than declared, and `Array.prototype[0]` throws.
function withThrowingArrayIndex(fn) {
  Object.defineProperty(Array.prototype, 0, {
    configurable: true,
    get() {
      throw new Error("index boom");
    },
  });
  try {
    return fn();
  } finally {
    delete Array.prototype[0];
  }
}
cases.missing_argument_throwing_index_sync = () => {
  const lib = Deno.dlopen(libPath, {
    get_add_u32_ptr: { parameters: [], result: "pointer" },
  });
  const fn = new Deno.UnsafeFnPointer(lib.symbols.get_add_u32_ptr(), {
    parameters: ["u32", "u32"],
    result: "u32",
  });
  assertThrowsSync(
    () => withThrowingArrayIndex(() => fn.call()),
    Error,
    "index boom",
  );
};
cases.missing_argument_throwing_symbol_index = () => {
  const lib = Deno.dlopen(libPath, {
    get_add_u32_ptr: { parameters: [], result: "pointer" },
  });
  const fn = new Deno.UnsafeFnPointer(lib.symbols.get_add_u32_ptr(), {
    parameters: ["u32"],
    result: "u32",
  });
  Object.defineProperty(Array.prototype, 0, {
    configurable: true,
    get() {
      throw Symbol("nope");
    },
  });
  try {
    fn.call();
  } catch (error) {
    // A generic Error with fallback text, not a TypeError.
    if (error.constructor !== Error || error.message === "") {
      throw new Error(`unexpected error: ${error.constructor.name}`);
    }
    return;
  } finally {
    delete Array.prototype[0];
  }
  throw new Error("expected an error to be thrown");
};
cases.missing_argument_throwing_index_nonblocking = async () => {
  const lib = Deno.dlopen(libPath, {
    get_add_u32_ptr: { parameters: [], result: "pointer" },
  });
  const fn = new Deno.UnsafeFnPointer(lib.symbols.get_add_u32_ptr(), {
    parameters: ["u32", "u32"],
    result: "u32",
    nonblocking: true,
  });
  let thrown;
  try {
    await withThrowingArrayIndex(() => fn.call());
  } catch (error) {
    thrown = error;
  }
  if (!(thrown instanceof Error) || !thrown.message.includes("index boom")) {
    throw new Error(`expected the getter's error, got ${thrown}`);
  }
};
cases.missing_argument_throwing_index_symbol_nonblocking = async () => {
  const lib = Deno.dlopen(libPath, {
    add_u32: {
      parameters: ["u32", "u32"],
      result: "u32",
      nonblocking: true,
    },
  });
  let thrown;
  try {
    await withThrowingArrayIndex(() => lib.symbols.add_u32());
  } catch (error) {
    thrown = error;
  }
  if (!(thrown instanceof Error) || !thrown.message.includes("index boom")) {
    throw new Error(`expected the getter's error, got ${thrown}`);
  }
};

if (Deno.args[0] === "--list") {
  console.log(Object.keys(cases).join("\n"));
} else {
  const name = Deno.args[0];
  if (!Object.hasOwn(cases, name)) {
    throw new Error(`unknown case: ${name}`);
  }
  await cases[name]();
  console.log(`ok ${name}`);
}
