// Runs `ende` with stdout and stderr piped and NO_COLOR unset, and reports
// whether either stream had an escape code.
const env = Ende.env.toObject();
for (const name of ["NO_COLOR", "FORCE_COLOR", "ENDE_NO_COLOR", "TERM"]) {
  delete env[name];
}

const cases: [string, string[], Record<string, string>, string?][] = [
  ["error", ["run", "missing.ts"], {}],
  ["console", ["run", "console.ts"], {}],
  ["test", ["test", "passing_test.ts"], {}],
  ["lint", ["lint", "lint_problem.ts"], {}],
  ["type_check_hint", ["run", "--check", "type_error.ts"], {}],
  ["outdated", ["outdated"], {}, "outdated"],
  ["dumb_terminal", ["run", "console.ts"], { TERM: "dumb" }],
  // FORCE_COLOR=0 is off, for Ende's output and for the program's.
  ["force_color_zero", ["run", "console.ts"], { FORCE_COLOR: "0" }],
  // --no-color beats FORCE_COLOR, for the program's output too.
  ["no_color_flag", ["run", "--no-color", "console.ts"], {
    FORCE_COLOR: "1",
  }],
  // The control: the escape codes are found when they are there.
  ["forced", ["run", "missing.ts"], { FORCE_COLOR: "1" }],
  // FORCE_COLOR wins over NO_COLOR, as in Node.
  ["forced_over_no_color", ["run", "missing.ts"], {
    FORCE_COLOR: "1",
    NO_COLOR: "1",
  }],
];

for (const [name, args, extraEnv, cwd] of cases) {
  const output = await new Ende.Command(Ende.execPath(), {
    args,
    cwd,
    env: { ...env, ...extraEnv },
    clearEnv: true,
    stdout: "piped",
    stderr: "piped",
  }).output();
  const text = new TextDecoder().decode(output.stdout) +
    new TextDecoder().decode(output.stderr);
  console.log(
    `${name}: escape codes ${text.includes("\x1b") ? "found" : "none"}`,
  );
  if (args.includes("console.ts")) {
    console.log(new TextDecoder().decode(output.stdout).trim());
  }
}
