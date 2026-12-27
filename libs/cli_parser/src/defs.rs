// Copyright 2018-2026 the Deno authors. MIT license.
//! Static command definitions for the Ende CLI.
//!
//! All definitions are `const` - they live in `.rodata` and cost zero
//! runtime initialization.

use crate::types::*;

/// Allowed values for the executable `--ext` flag (run/serve/eval/test/bench/
/// compile/desktop/lint), mirroring clap's `executable_ext_arg`.
const EXECUTABLE_EXTS: &[&str] =
  &["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"];

/// Supported `--target` triples for `compile`/`desktop`. Matches the targets
/// Ende releases build (.github/workflows/release.ts). (Ende only.) A test in
/// cli/standalone/runtime_sums.rs checks they are the release targets.
pub const SUPPORTED_OS: &[&str] = &[
  "x86_64-unknown-linux-gnu",
  "aarch64-unknown-linux-gnu",
  "x86_64-pc-windows-msvc",
  "aarch64-apple-darwin",
];

// ============================================================
// Shared arg groups
// ============================================================

pub static PERMISSION_ARGS: &[ArgDef] = &[
  ArgDef::new("allow-all")
    .short('A')
    .long("allow-all")
    .set_true()
.help("Allow all permissions")
.hidden(),
  ArgDef::new("allow-read")
    .short('R')
    .long("allow-read")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("deny-read")
    .long("deny-read")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("ignore-read")
    .long("ignore-read")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("allow-write")
    .short('W')
    .long("allow-write")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("deny-write")
    .long("deny-write")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("allow-net")
    .short('N')
    .long("allow-net")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("deny-net")
    .long("deny-net")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("allow-env")
    .short('E')
    .long("allow-env")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("deny-env")
    .long("deny-env")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("ignore-env")
    .long("ignore-env")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("allow-run")
    .long("allow-run")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("deny-run")
    .long("deny-run")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("allow-sys")
    .short('S')
    .long("allow-sys")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("deny-sys")
    .long("deny-sys")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.hidden(),
  ArgDef::new("allow-ffi")
    .long("allow-ffi")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("deny-ffi")
    .long("deny-ffi")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
.hidden(),
  ArgDef::new("allow-import")
    .short('I')
    .long("allow-import")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("Allow importing from remote hosts. Optionally specify allowed IP addresses and host names, with ports as necessary. Default value: jsr.io:443,esm.sh:443,raw.esm.sh:443,cdn.jsdelivr.net:443,raw.githubusercontent.com:443,gist.githubusercontent.com:443")
.hidden(),
  ArgDef::new("deny-import")
    .long("deny-import")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("Deny importing from remote hosts. Optionally specify denied IP addresses and host names, with ports as necessary.")
.hidden(),
  ArgDef::new("no-prompt").long("no-prompt").set_true()
.hidden(),
  // Removed in Deno 2 — still accepted so we can print the deprecation
  // warning in `convert` instead of failing with "unexpected argument".
  ArgDef::new("allow-hrtime")
    .long("allow-hrtime")
    .set_true()
    .hidden(),
  ArgDef::new("deny-hrtime")
    .long("deny-hrtime")
    .set_true()
    .hidden(),
  ArgDef::new("permission-set")
    .short('P')
    .long("permission-set")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
.hidden(),
];

pub static COMPILE_ARGS: &[ArgDef] = &[
  ArgDef::new("no-check")
    .long("no-check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
    .value_parser(ValueParser::Choices(&["remote"]))
    .conflicts_with(&["check"])
.help("Skip type-checking. If the value of \"remote\" is supplied, diagnostic errors from remote modules will be ignored"),
  ArgDef::new("import-map")
    .long("import-map")
    .long_aliases(&["importmap"])
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
.help("Load import map file from local file or remote URL\n  Docs: https://docs.ende.sh/runtime/manual/basics/import_maps"),
  ArgDef::new("no-remote").long("no-remote").set_true()
.help("Do not resolve remote modules"),
  ArgDef::new("vendor")
    .long("vendor")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
    .value_parser(ValueParser::Bool)
.help("Toggles local vendor folder usage for remote modules"),
  ArgDef::new("config")
    .short('c')
    .long("config")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
// (Ende only.) No line break mid-sentence, as the help wraps.
.help("Configure different aspects of ende including TypeScript, linting, and code formatting.\n  Typically the configuration file will be called `ende.json` or `ende.jsonc` and automatically detected; in that case this flag is not necessary.\n  Docs: https://docs.ende.sh/go/config"),
  ArgDef::new("no-config")
    .long("no-config")
    .set_true()
    .conflicts_with(&["config"])
.help("Disable automatic loading of the configuration file"),
  ArgDef::new("reload")
    .short('r')
    .long("reload")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("Reload source code cache (recompile TypeScript). With no value, reloads everything. Pass a comma-separated list of specifiers to reload only those modules; jsr:@ende/http/file-server,jsr:@ende/assert/equals reloads specific modules."),
  ArgDef::new("lock")
    .long("lock")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    // (Ende only.) A path only after `=`: `--lock main.ts` is the default
    // lockfile and the file main.ts.
    .require_equals()
.help("Check the specified lock file. (If value is not provided, defaults to \"./ende.lock\")"),
  ArgDef::new("no-lock").long("no-lock").set_true()
.help("Disable auto discovery of the lock file"),
  ArgDef::new("frozen-lockfile")
    .long("frozen-lockfile")
    .long_aliases(&["frozen"])
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
    .value_parser(ValueParser::Bool)
.help("Error out if lockfile is out of date"),
  ArgDef::new("cert")
    .long("cert")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
.help("Load certificate authority from PEM encoded file"),
  ArgDef::new("unsafely-ignore-certificate-errors")
    .long("unsafely-ignore-certificate-errors")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("DANGER: Disables verification of TLS certificates"),
  ArgDef::new("min-dep-age")
    .long("min-dep-age")
    .long_aliases(&["minimum-dependency-age"])
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_parser(ValueParser::MinutesDurationOrDate)
.help("(Unstable) The age in minutes, ISO-8601 duration or RFC3339 absolute timestamp (e.g. '120' for two hours, 'P2D' for two days, '2025-09-16' for cutoff date, '2025-09-16T12:00:00+00:00' for cutoff time, '0' to disable)"),
];

pub static INSPECT_ARGS: &[ArgDef] = &[
  ArgDef::new("inspect")
    .long("inspect")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
.help("Activate inspector on host:port [default: 127.0.0.1:9229]. Host and port are optional. Using port 0 will assign a random free port."),
  ArgDef::new("inspect-brk")
    .long("inspect-brk")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
.help("Activate inspector on host:port, wait for debugger to connect and break at the start of user script"),
  ArgDef::new("inspect-wait")
    .long("inspect-wait")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
.help("Activate inspector on host:port and wait for debugger to connect before running user code"),
  ArgDef::new("inspect-publish-uid")
    .long("inspect-publish-uid")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
];

pub static RUNTIME_MISC_ARGS: &[ArgDef] = &[
  ArgDef::new("cached-only").long("cached-only").set_true()
.help("Require that remote dependencies are already cached"),
  ArgDef::new("location")
    .long("location")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
.help("Value of globalThis.location used by some web APIs"),
  ArgDef::new("v8-flags")
    .long("v8-flags")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("To see a list of all available flags use --v8-flags=--help\n  Flags can also be set via the ENDE_V8_FLAGS environment variable.\n  Any flags set with this flag are appended after the ENDE_V8_FLAGS environment variable"),
  ArgDef::new("seed")
    .long("seed")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_parser(ValueParser::U64)
.help("Set the random number generator seed"),
  ArgDef::new("enable-testing-features")
    .long("enable-testing-features-do-not-use")
    .long_aliases(&["enable-testing-features"])
    .set_true()
    .hidden()
.help("INTERNAL: Enable internal features used during integration testing"),
  ArgDef::new("trace-ops")
    .long("trace-ops")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
    .hidden()
.help("Trace low-level op calls"),
  ArgDef::new("eszip-internal-do-not-use")
    .long("eszip-internal-do-not-use")
    .set_true()
    .hidden(),
  ArgDef::new("preload")
    .long("preload")
    .action(ArgAction::Append)
    .num_args(NumArgs::Exact(1))
.help("A list of files that will be executed before the main module"),
];

pub static CPU_PROF_ARGS: &[ArgDef] = &[
  ArgDef::new("cpu-prof").long("cpu-prof").set_true().hidden()
.help("Start the V8 CPU profiler on startup and write the profile to disk on exit. Profiles are written to the current directory by default"),
  ArgDef::new("cpu-prof-dir")
    .long("cpu-prof-dir")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .hidden()
.help("Directory where the V8 CPU profiles will be written. Implicitly enables --cpu-prof"),
  ArgDef::new("cpu-prof-name")
    .long("cpu-prof-name")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .hidden()
.help("Filename for the CPU profile (defaults to CPU.<timestamp>.<pid>.cpuprofile)"),
  ArgDef::new("cpu-prof-interval")
    .long("cpu-prof-interval")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_parser(ValueParser::U32)
    .hidden()
.help("Sampling interval in microseconds for CPU profiling (default: 1000)"),
  ArgDef::new("cpu-prof-md")
    .long("cpu-prof-md")
    .set_true()
    .hidden()
.help("Generate a human-readable markdown report alongside the CPU profile"),
  ArgDef::new("cpu-prof-flamegraph")
    .long("cpu-prof-flamegraph")
    .set_true()
    .hidden()
.help("Generate an SVG flamegraph alongside the CPU profile"),
];

// All unstable feature flags from runtime/features/gen.rs.
// Keep in sync with UNSTABLE_FEATURES.
/// The deprecated bare `--unstable` flag. Hidden everywhere except `vendor`,
/// which defines its own visible copy (clap's `UnstableArgsConfig::None` vs
/// `ResolutionOnly`).
pub static UNSTABLE_DEPRECATED_ARG: &[ArgDef] = &[
  ArgDef::new("unstable").long("unstable").set_true().hidden()
.help("The `--unstable` flag has been deprecated. Use granular `--unstable-*` flags instead\n  To view the list of individual unstable feature flags, run this command again with --help=unstable"),
];

/// The granular `--unstable-*` feature flags. clap attaches these to every
/// subcommand, so any command that omits them will reject flags the old
/// parser accepted.
pub static UNSTABLE_FEATURE_ARGS: &[ArgDef] = &[
  ArgDef::new("unstable-broadcast-channel")
    .long("unstable-broadcast-channel")
    .set_true()
    .hidden()
.help("Enable unstable `BroadcastChannel` API"),
  ArgDef::new("unstable-cron")
    .long("unstable-cron")
    .set_true()
    .hidden()
.help("Enable unstable `Ende.cron` API"),
  ArgDef::new("unstable-ffi")
    .long("unstable-ffi")
    .set_true()
    .hidden()
.help("Enable unstable FFI APIs"),
  ArgDef::new("unstable-fs")
    .long("unstable-fs")
    .set_true()
    .hidden()
.help("Enable unstable file system APIs"),
  ArgDef::new("unstable-http")
    .long("unstable-http")
    .set_true()
    .hidden()
.help("Enable unstable HTTP APIs"),
  ArgDef::new("unstable-lazy-dynamic-imports")
    .long("unstable-lazy-dynamic-imports")
    .set_true()
    .hidden()
.help("Lazily loads statically analyzable dynamic imports when not running with type checking. Warning: This may change the order of semver specifier resolution."),
  ArgDef::new("unstable-lockfile-v5")
    .long("unstable-lockfile-v5")
    .set_true()
    .hidden()
.help("Enable unstable lockfile v5"),
  ArgDef::new("unstable-net")
    .long("unstable-net")
    .set_true()
    .hidden()
.help("enable unstable net APIs"),
  ArgDef::new("unstable-no-legacy-abort")
    .long("unstable-no-legacy-abort")
    .set_true()
    .hidden()
.help("Enable abort signal in Ende.serve without legacy behavior. This will not abort the server when the request is handled successfully."),
  ArgDef::new("unstable-otel")
    .long("unstable-otel")
    .set_true()
    .hidden()
.help("Enable unstable OpenTelemetry features"),
  ArgDef::new("unstable-process")
    .long("unstable-process")
    .set_true()
    .hidden()
.help("Enable unstable process APIs"),
  ArgDef::new("unstable-raw-imports")
    .long("unstable-raw-imports")
    .set_true()
    .hidden()
.help("Enable unstable 'bytes' imports."),
  ArgDef::new("unstable-sloppy-imports")
    .long("unstable-sloppy-imports")
    .long_aliases(&["sloppy-imports"])
    .set_true()
    .hidden()
.help("Enable unstable resolving of specifiers by extension probing, .js to .ts, and directory probing"),
  ArgDef::new("unstable-subdomain-wildcards")
    .long("unstable-subdomain-wildcards")
    .set_true()
    .hidden()
.help("Enable subdomain wildcards support for the `--allow-net` flag"),
  ArgDef::new("unstable-temporal")
    .long("unstable-temporal")
    .set_true()
    .hidden()
    .help("Enable unstable Temporal API"),
  ArgDef::new("unstable-tsc7")
    .long("unstable-tsc7")
    .set_true()
    .hidden()
    .help("Type-check with the bundled TypeScript 7 compiler"),
  ArgDef::new("unstable-unsafe-proto")
    .long("unstable-unsafe-proto")
    .long_aliases(&["unsafe-proto"])
    .set_true()
    .hidden()
.help("Enable unsafe __proto__ support. This is a security risk."),
  ArgDef::new("unstable-vsock")
    .long("unstable-vsock")
    .set_true()
    .hidden()
.help("Enable unstable VSOCK APIs"),
  ArgDef::new("unstable-webgpu")
    .long("unstable-webgpu")
    .set_true()
    .hidden()
.help("Enable unstable WebGPU APIs"),
  ArgDef::new("unstable-worker-options")
    .long("unstable-worker-options")
    .set_true()
    .hidden()
.help("Enable unstable Web Worker APIs"),
];

/// The only permission args accepted by commands that resolve a module graph
/// but never run it (`cache`, `check`, `doc`, `info`, `transpile`). Unlike
/// the flags in `PERMISSION_ARGS` these are shown in the normal options
/// table, since those commands have no "Permission options" section.
pub static IMPORT_PERMISSION_ARGS: &[ArgDef] = &[
  ArgDef::new("allow-import")
    .short('I')
    .long("allow-import")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
    .help("Allow importing from remote hosts. Optionally specify allowed IP addresses and host names, with ports as necessary. Default value: jsr.io:443,esm.sh:443,raw.esm.sh:443,cdn.jsdelivr.net:443,raw.githubusercontent.com:443,gist.githubusercontent.com:443"),
  ArgDef::new("deny-import")
    .long("deny-import")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
    .help("Deny importing from remote hosts. Optionally specify denied IP addresses and host names, with ports as necessary."),
];

// Standalone lock flags for subcommands that don't pull in COMPILE_ARGS
// (which also defines these). Do not combine LOCK_ARGS with COMPILE_ARGS on the
// same command or the arg names would collide.
pub static LOCK_ARGS: &[ArgDef] = &[
  ArgDef::new("lock")
    .long("lock")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    // (Ende only.) A path only after `=`: `--lock main.ts` is the default
    // lockfile and the file main.ts.
    .require_equals()
.help("Check the specified lock file. (If value is not provided, defaults to \"./ende.lock\")"),
  ArgDef::new("no-lock").long("no-lock").set_true()
.help("Disable auto discovery of the lock file"),
  ArgDef::new("frozen-lockfile")
    .long("frozen-lockfile")
    .long_aliases(&["frozen"])
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
    .value_parser(ValueParser::Bool)
.help("Error out if lockfile is out of date"),
];

// ============================================================
// Subcommand definitions
// ============================================================

// Shared between `run` and its alias-like `watch` subcommand
// (`ende watch` == `ende run --watch-hmr`).
static RUN_ARGS: &[ArgDef] = &[
  ArgDef::new("script_arg")
    .positional()
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    // (Ende only.) Required, but the CLI checks it: `ende run` lists the
    // tasks first (and `ende watch` says so in `convert`).
    .value_name("SCRIPT")
    .required_by_command()
.help("Script arg"),
  ArgDef::new("check")
    .long("check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
    .value_parser(ValueParser::Choices(&["all"]))
.help("Enable type-checking. This subcommand does not type-check by default; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
  ArgDef::new("watch")
    .long("watch")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
  ArgDef::new("hmr")
    .long("hmr")
    .long_aliases(&["watch-hmr", "unstable-hmr"])
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
    .conflicts_with(&["watch"])
.help("Watch for file changes and replace changed modules in the running process, if the program accepts that with import.meta.hot, as in Vite. Otherwise the process restarts.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
  ArgDef::new("watch-exclude")
    .long("watch-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
  ArgDef::new("no-clear-screen")
    .long("no-clear-screen")
    .set_true()
    .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
  ArgDef::new("ext")
    .long("ext")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
  ArgDef::new("env-file")
    .long("env-file")
    .long_aliases(&["env"])
    .action(ArgAction::Append)
    .num_args(NumArgs::Optional)
    .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ArgDef::new("no-code-cache")
    .long("no-code-cache")
    .set_true()
.help("Disable V8 code cache feature"),
  ArgDef::new("coverage")
    .long("coverage")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals()
    .conflicts_with(&["inspect", "inspect-brk", "inspect-wait"])
.help("Collect coverage profile data into DIR. If DIR is not specified, it uses 'coverage/'.\n  This option can also be set via the ENDE_COVERAGE_DIR environment variable."),
];

static RUN_ARG_GROUPS: &[&[ArgDef]] = &[
  UNSTABLE_DEPRECATED_ARG,
  UNSTABLE_FEATURE_ARGS,
  PERMISSION_ARGS,
  COMPILE_ARGS,
  INSPECT_ARGS,
  RUNTIME_MISC_ARGS,
  CPU_PROF_ARGS,
];

pub static RUN_SUBCOMMAND: CommandDef = CommandDef {
  name: "run",
  about: "Run a JavaScript or TypeScript program, or a task",
  examples: &[
    Example {
      about: "Run a local file",
      command: "ende run main.ts",
    },
    Example {
      about: "Allow network access to one host",
      command: "ende run --allow-net=example.com main.ts",
    },
    Example {
      about: "Read the program from stdin",
      command: "cat main.ts | ende run -",
    },
  ],
  docs: Some("https://docs.ende.sh/go/run"),
  aliases: &[],
  args: RUN_ARGS,
  arg_groups: RUN_ARG_GROUPS,
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: true,
};

pub static WATCH_SUBCOMMAND: CommandDef = CommandDef {
  name: "watch",
  about: "Run a JavaScript or TypeScript program, watching for file changes and hot-replacing modules",
  examples: &[Example {
    about: "Run a file, replacing modules or restarting it as files change",
    command: "ende watch main.ts",
  }],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/watch/"),
  aliases: &[],
  args: RUN_ARGS,
  arg_groups: RUN_ARG_GROUPS,
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: true,
};

pub static SERVE_SUBCOMMAND: CommandDef = CommandDef {
  name: "serve",
  about: "Run a server",
  examples: &[
    Example {
      about: "Serve the default export of a file",
      command: "ende serve server.ts",
    },
    Example {
      about: "Serve on port 5050, restarting on changes",
      command: "ende serve --watch --port 5050 server.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/serve"),
  aliases: &[],
  args: &[
    ArgDef::new("script_arg")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      // (Ende only.) Without one, it served the current folder and failed.
      .value_name("SCRIPT")
      .required()
      .needs("a script to serve")
.help("Script arg"),
    ArgDef::new("port")
      .long("port")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::U16)
.help("The TCP port to serve on. Pass 0 to pick a random free port [default: 8000]"),
    ArgDef::new("host")
      .long("host")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("The TCP address to serve on, defaulting to 0.0.0.0 (all interfaces)"),
    ArgDef::new("open").long("open").set_true()
.help("Open the browser on the address that the server is running on."),
    ArgDef::new("parallel").long("parallel").set_true()
.help("Run multiple server workers in parallel. Parallelism defaults to the number of available CPUs or the value of the ENDE_JOBS environment variable"),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Enable type-checking. This subcommand does not type-check by default; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
    ArgDef::new("hmr")
      .long("watch-hmr")
      .long_aliases(&["unstable-hmr"])
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
      .conflicts_with(&["watch"])
.help("Watch for file changes and replace changed modules in the running process, if the program accepts that with import.meta.hot, as in Vite. Otherwise the process restarts.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
    ArgDef::new("env-file")
      .long("env-file")
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("no-code-cache")
      .long("no-code-cache")
      .set_true()
.help("Disable V8 code cache feature"),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
    CPU_PROF_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: true,
};

pub static EVAL_SUBCOMMAND: CommandDef = CommandDef {
  name: "eval",
  about: "Evaluate a script from the command line",
  examples: &[
    Example {
      about: "Run code given on the command line",
      command: "ende eval \"console.log(1 + 2)\"",
    },
    Example {
      about: "Print the value of an expression",
      command: "ende eval -p \"2 ** 10\"",
    },
  ],
  docs: Some("https://docs.ende.sh/go/eval"),
  aliases: &[],
  args: &[
    ArgDef::new("code_arg")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      // (Ende only.) No code is a usage error, not an empty program.
      .value_name("CODE")
      .required()
      .needs("code to run")
.help("Code to evaluate"),
    ArgDef::new("print").short('p').long("print").set_true()
.help("print result to stdout"),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Enable type-checking. This subcommand does not type-check by default; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
    CPU_PROF_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: false,
};

pub static FMT_SUBCOMMAND: CommandDef = CommandDef {
  name: "fmt",
  about: "Format source files",
  examples: &[
    Example {
      about: "Format the files in this folder and below",
      command: "ende fmt",
    },
    Example {
      about: "Check the formatting without changing any file",
      command: "ende fmt --check",
    },
    Example {
      about: "Format code from stdin",
      command: "cat main.ts | ende fmt -",
    },
  ],
  docs: Some("https://docs.ende.sh/go/fmt"),
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore),
    ArgDef::new("check").long("check").set_true()
.help("Check if the source files are formatted"),
    ArgDef::new("fail-fast")
      .long("fail-fast")
      .long_aliases(&["failfast"])
      .set_true()
      .requires(&["check"])
.help("Stop checking files on first format error"),
    ArgDef::new("permit-no-files")
      .long("permit-no-files")
      .set_true()
.help("Don't return an error code if no files were found"),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["files"])
      .value_parser(ValueParser::Choices(&[
        "ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs", "md", "json",
        "jsonc", "css", "scss", "less", "html", "xml", "svg", "svelte", "vue",
        "astro", "yml", "yaml", "ipynb", "sql", "vto", "njk",
      ]))
.help("Set content type of the supplied file"),
    ArgDef::new("ignore")
      .long("ignore")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Ignore formatting particular source files"),
    ArgDef::new("use-tabs")
      .long("use-tabs")
      .long_aliases(&["options-use-tabs"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Bool)
.help("Use tabs instead of spaces for indentation [default: false]"),
    ArgDef::new("line-width")
      .long("line-width")
      .long_aliases(&["options-line-width"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::NonZeroU32)
.help("Define maximum line width [default: 80]"),
    ArgDef::new("indent-width")
      .long("indent-width")
      .long_aliases(&["options-indent-width"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::NonZeroU8)
.help("Define indentation width [default: 2]"),
    ArgDef::new("single-quote")
      .long("single-quote")
      .long_aliases(&["options-single-quote"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Bool)
.help("Use single quotes [default: false]"),
    ArgDef::new("prose-wrap")
      .long("prose-wrap")
      .long_aliases(&["options-prose-wrap"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(&["always", "never", "preserve"]))
.help("Define how prose should be wrapped [default: always]"),
    ArgDef::new("no-semicolons")
      .long("no-semicolons")
      .long_aliases(&["options-no-semicolons"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Bool)
.help("Don't use semicolons except where necessary [default: false]"),
    ArgDef::new("config")
      .short('c')
      .long("config")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
// (Ende only.) No line break mid-sentence, as the help wraps.
.help("Configure different aspects of ende including TypeScript, linting, and code formatting.\n  Typically the configuration file will be called `ende.json` or `ende.jsonc` and automatically detected; in that case this flag is not necessary.\n  Docs: https://docs.ende.sh/go/config"),
    ArgDef::new("no-config").long("no-config").set_true()
.help("Disable automatic loading of the configuration file"),
    ArgDef::new("no-editorconfig")
      .long("no-editorconfig")
      .set_true()
.help("Don't read .editorconfig files to infer formatting options [default: false]"),
    ArgDef::new("unstable-component")
      .long("unstable-component")
      .set_true()
.help("Enable formatting Svelte, Vue, Astro and Angular files"),
    ArgDef::new("unstable-sql").long("unstable-sql").set_true()
.help("Enable formatting SQL files."),
    ArgDef::new("unstable-css")
      .long("unstable-css")
      .set_true()
      .hidden()
.help("Enable formatting CSS, SCSS and Less files"),
    ArgDef::new("unstable-html")
      .long("unstable-html")
      .set_true()
      .hidden()
.help("Enable formatting HTML files"),
    ArgDef::new("unstable-yaml")
      .long("unstable-yaml")
      .set_true()
      .hidden()
.help("Enable formatting YAML files"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static LINT_SUBCOMMAND: CommandDef = CommandDef {
  name: "lint",
  about: "Lint source files",
  examples: &[
    Example {
      about: "Lint the files in this folder and below",
      command: "ende lint",
    },
    Example {
      about: "Fix the problems that can be fixed",
      command: "ende lint --fix",
    },
    Example {
      about: "List the lint rules",
      command: "ende lint --rules",
    },
  ],
  docs: Some("https://docs.ende.sh/go/lint"),
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore),
    ArgDef::new("rules").long("rules").set_true()
.help("List available rules"),
    ArgDef::new("fix").long("fix").set_true()
.help("Fix any linting errors for rules that support it"),
    ArgDef::new("rules-tags")
      .long("rules-tags")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Use set of rules with a tag"),
    ArgDef::new("rules-include")
      .long("rules-include")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
      .conflicts_with(&["rules"])
.help("Include lint rules"),
    ArgDef::new("rules-exclude")
      .long("rules-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
      .conflicts_with(&["rules"])
.help("Exclude lint rules"),
    ArgDef::new("json").long("json").set_true()
.help("Output lint result in JSON format"),
    ArgDef::new("compact")
      .long("compact")
      .set_true()
      .conflicts_with(&["json"])
.help("Output lint result in compact format"),
    ArgDef::new("ignore")
      .long("ignore")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Ignore linting particular source files"),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
    ArgDef::new("permit-no-files")
      .long("permit-no-files")
      .set_true()
.help("Don't return an error code if no files were found"),
    ArgDef::new("config")
      .short('c')
      .long("config")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
// (Ende only.) No line break mid-sentence, as the help wraps.
.help("Configure different aspects of ende including TypeScript, linting, and code formatting.\n  Typically the configuration file will be called `ende.json` or `ende.jsonc` and automatically detected; in that case this flag is not necessary.\n  Docs: https://docs.ende.sh/go/config"),
    ArgDef::new("no-config").long("no-config").set_true()
.help("Disable automatic loading of the configuration file"),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Specify the file extension to lint when reading from stdin. For example, use `jsx` to lint JSX files or `tsx` for TSX files. This argument is necessary because stdin input does not automatically infer the file type. Example usage: `cat file.jsx | ende lint - --ext=jsx`."),
    ArgDef::new("allow-import")
      .short('I')
      .long("allow-import")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Allow importing from remote hosts. Optionally specify allowed IP addresses and host names, with ports as necessary. Default value: jsr.io:443,esm.sh:443,raw.esm.sh:443,cdn.jsdelivr.net:443,raw.githubusercontent.com:443,gist.githubusercontent.com:443"),
    ArgDef::new("deny-import")
      .long("deny-import")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Deny importing from remote hosts. Optionally specify denied IP addresses and host names, with ports as necessary."),
  ],
  // NOTE: lint takes only import permission args, no other permission
  // args (see issue #27336).
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static TEST_SUBCOMMAND: CommandDef = CommandDef {
  name: "test",
  about: "Run tests",
  examples: &[
    Example {
      about: "Run every test file in this folder and below",
      command: "ende test",
    },
    Example {
      about: "Run one file",
      command: "ende test src/fetch_test.ts",
    },
    Example {
      about: "Run the tests whose names match",
      command: "ende test --filter \"parses dates\"",
    },
  ],
  docs: Some("https://docs.ende.sh/go/test"),
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
.help("List of file names to run"),
    ArgDef::new("doc").long("doc").set_true()
.help("Evaluate code blocks in JSDoc and Markdown"),
    ArgDef::new("no-run").long("no-run").set_true()
.help("Cache test modules, but don't run tests"),
    ArgDef::new("coverage")
      .long("coverage")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .conflicts_with(&["inspect", "inspect-brk", "inspect-wait"])
.help("Collect coverage profile data into DIR. If DIR is not specified, it uses 'coverage/'.\n  This option can also be set via the ENDE_COVERAGE_DIR environment variable."),
    ArgDef::new("clean").long("clean").set_true()
.help("Empty the temporary coverage profile data directory before running tests.\n  Note: running multiple `ende test --clean` calls in series or parallel for the same coverage directory may cause race conditions."),
    ArgDef::new("fail-fast")
      .long("fail-fast")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::NonZeroUsize)
.help("Stop after N errors. Defaults to stopping after first failure"),
    ArgDef::new("filter")
      .long("filter")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Run tests with this string or regexp pattern in the test name"),
    ArgDef::new("shuffle")
      .long("shuffle")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::U64)
.help("Shuffle the order in which the tests are run"),
    ArgDef::new("parallel").long("parallel").set_true()
.help("Run test modules in parallel. Parallelism defaults to the number of available CPUs or the value of the ENDE_JOBS environment variable"),
    ArgDef::new("sanitize-ops").long("sanitize-ops").set_true()
.help("Enable the ops sanitizer, which ensures that all async ops started in a test are completed before the test ends"),
    ArgDef::new("sanitize-resources")
      .long("sanitize-resources")
      .set_true()
.help("Enable the resources sanitizer, which ensures that all resources opened in a test are closed before the test ends"),
    ArgDef::new("coverage-threshold")
      .long("coverage-threshold")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .require_equals()
      .requires(&["coverage"])
      .value_parser(ValueParser::U32Range(0, 100))
.help("Fail if coverage is below this percentage (0-100). Requires --coverage"),
    ArgDef::new("update-snapshots")
      .short('u')
      .long("update-snapshots")
      .set_true()
.help("Update snapshots created with `t.assertSnapshot()` instead of failing when they do not match"),
    ArgDef::new("trace-leaks")
      .long("trace-leaks")
      .set_true()
      .hidden()
.help("Enable tracing of leaks. Useful when debugging leaking ops in test, but impacts test execution time"),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
      .conflicts_with(&["no-run", "coverage"])
.help("Watch for file changes and restart process automatically.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
    ArgDef::new("reporter")
      .long("reporter")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      // (Ende only.) `json` too.
      .value_parser(ValueParser::Choices(&["pretty", "dot", "junit", "tap", "json"]))
.help("Select reporter to use. Default to 'pretty'"),
    // (Ende only.) The JSON reporter by another name, as the other commands
    // that print JSON spell it.
    ArgDef::new("json")
      .long("json")
      .set_true()
      .conflicts_with(&["reporter"])
      .help("Print the results as versioned JSON on stdout (the same as --reporter=json)"),
    ArgDef::new("junit-path")
      .long("junit-path")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Write a JUnit XML test report to PATH. Use '-' to write to stdout which is the default when PATH is not provided"),
    ArgDef::new("hide-stacktraces")
      .long("hide-stacktraces")
      .set_true()
.help("Hide stack traces for errors in failure test results."),
    ArgDef::new("retry")
      .long("retry")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::U32)
.help("Re-run failing tests up to NUMBER times. A test passes if any attempt passes. Tests that set their own `retry` option take precedence"),
    ArgDef::new("repeats")
      .long("repeats")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::U32)
.help("Run each test NUMBER additional times. Every repetition must pass. Tests that set their own `repeats` option take precedence"),
    ArgDef::new("shard")
      .long("shard")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .require_equals()
.help("Run only the test files for shard INDEX of COUNT, e.g. --shard=2/3.\n  The discovered test files are sorted and split into COUNT consecutive groups; INDEX is 1-based. Useful for splitting a run across machines."),
    ArgDef::new("changed")
      .long("changed")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .conflicts_with(&["watch"])
.help("Run only test modules affected by files changed in git.\n  With no value, uses uncommitted changes (staged, unstaged and untracked).\n  Pass a git ref to compare against, e.g. --changed=main or --changed=HEAD~1."),
    ArgDef::new("related")
      .long("related")
      .action(ArgAction::Append)
      .num_args(NumArgs::Exact(1))
      .require_equals()
      .conflicts_with(&["watch"])
.help("Run only test modules that depend on the given source files"),
    ArgDef::new("coverage-raw-data-only")
      .long("coverage-raw-data-only")
      .set_true()
.help("Only collect raw coverage data, without generating a report"),
    ArgDef::new("ignore")
      .long("ignore")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Ignore files"),
    ArgDef::new("env-file")
      .long("env-file")
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("permit-no-files")
      .long("permit-no-files")
      .set_true()
.help("Don't return an error code if no files were found"),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Set type-checking behavior. This subcommand type-checks local modules by default, so passing --check is redundant; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: false,
};

pub static UPGRADE_SUBCOMMAND: CommandDef = CommandDef {
  name: "upgrade",
  about: "Upgrade ende executable to given version",
  examples: &[
    Example {
      about: "Upgrade to the latest version (network)",
      command: "ende upgrade",
    },
    Example {
      about: "Install a given version (network)",
      command: "ende upgrade 2026.10.14",
    },
    Example {
      about: "See what would change, without replacing anything (network)",
      command: "ende upgrade --dry-run",
    },
  ],
  docs: Some("https://docs.ende.sh/go/upgrade"),
  aliases: &[],
  args: &[
    ArgDef::new("dry-run")
      // (Ende only.) `-n` is --dry-run wherever there is one.
      .short('n')
      .long("dry-run")
      .set_true()
      .help("Perform all checks without replacing old exe"),
    ArgDef::new("force")
      .short('f')
      .long("force")
      .set_true()
      .help("Replace current exe even if not out-of-date"),
    ArgDef::new("version")
      .long("version")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .help("The version to upgrade to"),
    ArgDef::new("output")
      .short('o')
      .long("output")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .help("The path to output the updated version to"),
    ArgDef::new("cert")
      .long("cert")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .help("Load certificate authority from PEM encoded file"),
    ArgDef::new("unsafely-ignore-certificate-errors")
      .long("unsafely-ignore-certificate-errors")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
      .help("DANGER: Disables verification of TLS certificates"),
    ArgDef::new("version-positional")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_name("VERSION")
      .help("Version (v2026.10.14), or pr 12345 to install from a PR"),
    // (Ende only.) Hidden from the usage line: VERSION's help explains
    // `pr 12345`.
    ArgDef::new("pr-number-positional")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .hidden(),
    ArgDef::new("pr")
      .long("pr")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_name("NUMBER")
      // (Ende only.)
      .help("Install the build of a pull request, by its number (needs the GitHub CLI, `gh`)"),
    ArgDef::new("checksum")
      .long("checksum")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .help(
        "Verify the downloaded archive against the provided SHA256 checksum",
      ),
    ArgDef::new("branch")
      .long("branch")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_name("BRANCH")
      // (Ende only.)
      .help("Install the latest build of a branch (needs the GitHub CLI, `gh`)"),
    ArgDef::new("no-delta")
      .long("no-delta")
      .set_true()
      .help("Disable delta updates and always download the full archive"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static CACHE_SUBCOMMAND: CommandDef = CommandDef {
  name: "cache",
  about: "Cache the dependencies",
  examples: &[
    Example {
      about: "Download and compile what a file imports (network)",
      command: "ende cache main.ts",
    },
  ],
  docs: None,
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Enable type-checking. This subcommand does not type-check by default; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS)),
    ArgDef::new("env-file")
      .long("env-file")
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    IMPORT_PERMISSION_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static CHECK_SUBCOMMAND: CommandDef = CommandDef {
  name: "check",
  about: "Type-check the dependencies",
  examples: &[
    Example {
      about: "Type-check the project's modules",
      command: "ende check",
    },
    Example {
      about: "Type-check one file and what it imports",
      command: "ende check main.ts",
    },
    Example {
      about: "Type-check remote modules too (network)",
      command: "ende check --all main.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/check"),
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore),
    ArgDef::new("all")
      .long("all")
      .set_true()
      .conflicts_with(&["no-remote"])
.help("Type-check all code, including remote modules"),
    ArgDef::new("remote")
      .long("remote")
      .set_true()
      .conflicts_with(&["no-remote"])
      .hidden()
.help("Type-check all modules, including remote ones"),
    ArgDef::new("doc").long("doc").set_true()
.help("Type-check code blocks in JSDoc as well as actual code"),
    ArgDef::new("doc-only")
      .long("doc-only")
      .set_true()
      .conflicts_with(&["doc"])
.help("Type-check code blocks in JSDoc and Markdown only"),
    ArgDef::new("check-js").long("check-js").set_true().hidden()
.help("Enable type-checking of JavaScript files (equivalent to `compilerOptions.checkJs: true`)"),
    ArgDef::new("desktop").long("desktop").set_true()
.help("Type-check using the type definitions for `ende desktop`"),
    ArgDef::new("no-code-cache")
      .long("no-code-cache")
      .set_true()
.help("Disable V8 code cache feature"),
    // (Ende only.)
    ArgDef::new("json")
      .long("json")
      .set_true()
      .conflicts_with(&["watch"])
      .help("Print the diagnostics (errors, warnings and suggestions) as versioned JSON on stdout"),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Only local files from entry point module graph are watched."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    COMPILE_ARGS,
    RUNTIME_MISC_ARGS,
    IMPORT_PERMISSION_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static INFO_SUBCOMMAND: CommandDef = CommandDef {
  name: "info",
  about: "Show info about cache or info related to source file",
  examples: &[
    Example {
      about: "Show where Ende keeps its caches",
      command: "ende info",
    },
    Example {
      about: "Show a file's dependency tree",
      command: "ende info main.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/info"),
  aliases: &[],
  args: &[
    ArgDef::new("file")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional),
    ArgDef::new("json").long("json").set_true()
.help("UNSTABLE: Outputs the information in JSON format"),
    ArgDef::new("location")
      .long("location")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .conflicts_with(&["file"])
.help("Show files used for origin bound APIs like the Web Storage API when running a script with --location=<HREF>"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS, IMPORT_PERMISSION_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static DOC_SUBCOMMAND: CommandDef = CommandDef {
  name: "doc",
  about: "Generate and show documentation for a module or built-ins",
  examples: &[
    Example {
      about: "Show the documentation of a module",
      command: "ende doc mod.ts",
    },
    Example {
      about: "Write HTML documentation to ./docs",
      command: "ende doc --html --name=\"My library\" mod.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/doc"),
  aliases: &[],
  args: &[
    ArgDef::new("source_file")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      // (Ende only.) A name users know.
      .value_name("FILES"),
    ArgDef::new("json").long("json").set_true()
.help("Output documentation in JSON format"),
    ArgDef::new("private").long("private").set_true()
.help("Output private documentation"),
    ArgDef::new("lint").long("lint").set_true()
.help("Output documentation diagnostics."),
    ArgDef::new("html")
      .long("html")
      .set_true()
      .conflicts_with(&["json"])
.help("Output documentation in HTML format"),
    ArgDef::new("name")
      .long("name")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("The name that will be used in the docs (ie for breadcrumbs)"),
    ArgDef::new("output")
      .long("output")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Directory for HTML documentation output"),
    ArgDef::new("category-docs")
      .long("category-docs")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["html"])
.help("Path to a JSON file keyed by category and an optional value of a markdown doc"),
    ArgDef::new("symbol-redirect-map")
      .long("symbol-redirect-map")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["html"])
.help("Path to a JSON file keyed by file, with an inner map of symbol to an external link"),
    ArgDef::new("default-symbol-map")
      .long("default-symbol-map")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["html"])
.help("Uses the provided mapping of default name to wanted name for usage blocks"),
    ArgDef::new("strip-trailing-html")
      .long("strip-trailing-html")
      .set_true()
      .requires(&["html"])
.help("Remove trailing .html from various links. Will still generate files with a .html extension"),
    ArgDef::new("filter")
      .long("filter")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .conflicts_with(&["json", "lint", "html"])
.help("Dot separated path to symbol"),
    ArgDef::new("builtin").long("builtin").set_true(),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS, IMPORT_PERMISSION_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static TASK_SUBCOMMAND: CommandDef = CommandDef {
  name: "task",
  about: "Run a task defined in the configuration file",
  examples: &[
    Example {
      about: "List the tasks (in a project)",
      command: "ende task",
    },
    Example {
      about: "Run a task (in a project)",
      command: "ende task dev",
    },
    Example {
      about: "Run a task in every workspace member (in a project)",
      command: "ende task -r build",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/task/"),
  aliases: &[],
  args: &[
    ArgDef::new("task_name")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      // (Ende only.) A name users know.
      .value_name("TASK"),
    ArgDef::new("cwd")
      .long("cwd")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Specify the directory to run the task in"),
    ArgDef::new("config")
      .short('c')
      .long("config")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
// (Ende only.) No line break mid-sentence, as the help wraps.
.help("Configure different aspects of ende including TypeScript, linting, and code formatting.\n  Typically the configuration file will be called `ende.json` or `ende.jsonc` and automatically detected; in that case this flag is not necessary.\n  Docs: https://docs.ende.sh/go/config"),
    ArgDef::new("recursive")
      .short('r')
      .long("recursive")
      .set_true()
.help("Run the task in all projects in the workspace"),
    ArgDef::new("members")
      .long("members")
      .set_true()
      .conflicts_with(&["recursive", "filter"])
.help("Run the task in all workspace members, but not in the workspace root"),
    ArgDef::new("filter")
      // (Ende only.) `-f` is --force elsewhere; it still works here, with a
      // warning, for a release.
      .deprecated_short('f')
      .long("filter")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Filter members of the workspace by name, implies --recursive flag"),
    ArgDef::new("eval").long("eval").set_true()
.help("Evaluate the passed value as if it was a task in a configuration file"),
    ArgDef::new("if-present").long("if-present").set_true()
.help("Exit with code 0 instead of an error when the task is not found"),
    ArgDef::new("no-prefix").long("no-prefix").set_true()
.help("Disable prefixing the output of concurrently-executing tasks with the task name"),
    // (Ende only.) For the list of tasks; a task's own output is its own.
    ArgDef::new("json")
      .long("json")
      .set_true()
      .conflicts_with(&["task_name", "plain"])
      .help("List the tasks as versioned JSON on stdout, instead of running one"),
    ArgDef::new("plain")
      .long("plain")
      .set_true()
      .conflicts_with(&["task_name"])
      .help("List one task per line, tab-separated, with no colour, instead of running one"),
    ArgDef::new("jobs")
      .long("jobs")
      .short('j')
      .long_aliases(&["concurrency"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
// (Ende only.) One paragraph, which the help wraps.
.help("Maximum number of tasks to run concurrently. Overrides the ENDE_JOBS environment variable; defaults to the number of available CPUs. Use 1 to force sequential execution. Only affects runs where multiple tasks can run concurrently (workspace runs, or a task with parallelizable dependencies)"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("lock")
      .long("lock")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      // (Ende only.) A path only after `=`: `--lock main.ts` is the default
      // lockfile and the file main.ts.
      .require_equals()
.help("Check the specified lock file. (If value is not provided, defaults to \"./ende.lock\")"),
    ArgDef::new("no-lock").long("no-lock").set_true()
.help("Disable auto discovery of the lock file"),
    ArgDef::new("frozen-lockfile")
      .long("frozen-lockfile")
      .long_aliases(&["frozen"])
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Bool)
.help("Error out if lockfile is out of date"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: true,
};

pub static BENCH_SUBCOMMAND: CommandDef = CommandDef {
  name: "bench",
  about: "Run benchmarks",
  examples: &[
    Example {
      about: "Run every benchmark file in this folder and below",
      command: "ende bench",
    },
    Example {
      about: "Run one file",
      command: "ende bench parse_bench.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/bench"),
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
.help("List of file names to run"),
    ArgDef::new("filter")
      .long("filter")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Run benchmarks with this string or regexp pattern in the bench name"),
    ArgDef::new("json").long("json").set_true()
.help("UNSTABLE: Output benchmark result in JSON format"),
    ArgDef::new("no-run").long("no-run").set_true()
.help("Cache bench modules, but don't run benchmarks"),
    ArgDef::new("permit-no-files")
      .long("permit-no-files")
      .set_true()
.help("Don't return an error code if no files were found"),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Local files from entry point module graph are watched by default.\n  Additional paths might be watched by passing them as arguments to this flag."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
    ArgDef::new("ignore")
      .long("ignore")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Ignore files"),
    ArgDef::new("env-file")
      .long("env-file")
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Set type-checking behavior. This subcommand type-checks local modules by default, so passing --check is redundant; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: false,
};

pub static COMPILE_SUBCOMMAND: CommandDef = CommandDef {
  name: "compile",
  about: "Compile the script into a self contained executable",
  examples: &[
    Example {
      about: "Compile a program into ./main (network)",
      command: "ende compile main.ts",
    },
    Example {
      about: "Compile with all permissions, to a given path (network)",
      command: "ende compile -A -o dist/app main.ts",
    },
    Example {
      about: "Compile for Linux (network)",
      command: "ende compile --target=x86_64-unknown-linux-gnu main.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/compile"),
  aliases: &[],
  args: &[
    ArgDef::new("source_file")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      // (Ende only.) Required, but the CLI checks it, to tell a folder from
      // a file.
      .value_name("SCRIPT")
      .required_by_command(),
    ArgDef::new("output")
      .short('o')
      .long("output")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Output file (defaults to $PWD/<inferred-name>)"),
    ArgDef::new("target")
      .long("target")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(SUPPORTED_OS))
.help("Target OS architecture"),
    ArgDef::new("engine")
      .long("engine")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(&["v8", "quickjs"]))
      .help(
        "JS engine the compiled binary runs on (quickjs is smaller and experimental, and does not receive the same security updates as v8)",
      ),
    ArgDef::new("no-terminal").long("no-terminal").set_true()
.help("Hide terminal on Windows"),
    ArgDef::new("icon")
      .long("icon")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Set the icon of the executable on Windows (.ico)"),
    ArgDef::new("include")
      .long("include")
      .action(ArgAction::Append)
      .num_args(NumArgs::Exact(1))
.help("Includes an additional module or file/directory in the compiled executable.\n  Use this flag if a dynamically imported module or a web worker main module\n  fails to load in the executable or to embed a file or directory in the executable.\n  This flag can be passed multiple times, to include multiple additional modules."),
    ArgDef::new("exclude")
      .long("exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::Exact(1))
.help("Excludes a file/directory in the compiled executable.\n  Use this flag to exclude a specific file or directory within the included files.\n  For example, to exclude a certain folder in an included directory."),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("no-code-cache")
      .long("no-code-cache")
      .set_true()
.help("Disable V8 code cache feature"),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
    ArgDef::new("self-extracting")
      .long("self-extracting")
      .set_true()
.help("Create a self-extracting binary that extracts the embedded file system to disk on first run and then runs from there"),
    ArgDef::new("app-name")
      .long("app-name")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Stable identity for the compiled app.\n  Determines where origin-bound storage such as `localStorage` and `caches`\n  is persisted (under the platform's app data directory).\n  Defaults to the output file name. Set this to keep storage stable across renames."),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Set type-checking behavior. This subcommand type-checks local modules by default, so passing --check is redundant; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("watch")
      .long("watch")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Watch for file changes and restart process automatically.\n  Only local files from entry point module graph are watched."),
    ArgDef::new("watch-exclude")
      .long("watch-exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude provided files/patterns from watch mode"),
    ArgDef::new("no-clear-screen")
      .long("no-clear-screen")
      .set_true()
      .requires(&["watch"])
.help("Do not clear terminal screen when under watch mode"),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: true,
};

pub static COVERAGE_SUBCOMMAND: CommandDef = CommandDef {
  name: "coverage",
  about: "Print coverage reports",
  examples: &[
    Example {
      about: "Report the coverage of a test run with --coverage",
      command: "ende coverage",
    },
    Example {
      about: "Write the report as HTML",
      command: "ende coverage --html",
    },
  ],
  docs: Some("https://docs.ende.sh/go/coverage"),
  aliases: &[],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore),
    ArgDef::new("ignore")
      .long("ignore")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Ignore coverage files"),
    ArgDef::new("include")
      .long("include")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Include source files in the report"),
    ArgDef::new("exclude")
      .long("exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Exclude source files from the report"),
    ArgDef::new("lcov").long("lcov").set_true()
.help("Output coverage report in lcov format"),
    ArgDef::new("html").long("html").set_true()
.help("Output coverage report in HTML format in the given directory"),
    ArgDef::new("detailed").long("detailed").set_true()
.help("Output coverage report in detailed format in the terminal"),
    ArgDef::new("threshold")
      .long("threshold")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .require_equals()
.help("Fail if coverage is below this percentage (0-100), applied to line, branch, and function coverage.\n  Per-metric thresholds can be set in ende.json under \"coverage\": { \"thresholds\": { ... } }. The flag takes precedence."),
    ArgDef::new("output")
      .long("output")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .require_equals()
      .requires(&["lcov"])
.help("Exports the coverage report in lcov format to the given file.\n  If no --output arg is specified then the report is written to stdout."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static REPL_SUBCOMMAND: CommandDef = CommandDef {
  name: "repl",
  about: "Start an interactive Read-Eval-Print Loop (REPL) for Ende",
  examples: &[
    Example {
      about: "Start the REPL",
      command: "ende repl",
    },
    Example {
      about: "Run some code first",
      command: "ende repl --eval \"const answer = 42\"",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/repl/"),
  aliases: &[],
  args: &[
    ArgDef::new("eval")
      .long("eval")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Evaluates the provided code when the REPL starts"),
    ArgDef::new("eval-file")
      .long("eval-file")
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .value_delimiter(',')
.help("Evaluates the provided file(s) as scripts when the REPL starts. Accepts file paths and URLs"),
    ArgDef::new("json")
      .long("json")
      .set_true()
      // (Ende only.)
      .help("Take code and send results as JSON messages over file descriptor 3, instead of showing a prompt, for programs that drive the REPL"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static INSTALL_SUBCOMMAND: CommandDef = CommandDef {
  name: "install",
  about: "Installs dependencies either in the local project or globally to a bin directory",
  examples: &[
    Example {
      about: "Install the dependencies in ende.json (network, in a project)",
      command: "ende install",
    },
    Example {
      about: "Install what an entry point imports (network)",
      command: "ende install -e main.ts",
    },
    Example {
      about: "Install a tool on your PATH (network)",
      command: "ende install -g -N -R jsr:@ende/http/file-server",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/install/"),
  aliases: &["i"],
  args: &[
    ArgDef::new("cmd")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      // (Ende only.) A name users know.
      .value_name("PACKAGES"),
    ArgDef::new("global").short('g').long("global").set_true()
.help("Install a package or script as a globally available executable"),
    ArgDef::new("name")
      // (Ende only.) `-n` is --dry-run elsewhere; it still works here, with a
      // warning, for a release.
      .deprecated_short('n')
      .long("name")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["global"])
.help("Executable file name"),
    ArgDef::new("root")
      .long("root")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["global"])
.help("Installation root"),
    ArgDef::new("force")
      .short('f')
      .long("force")
      .set_true()
      .requires(&["global"])
.help("Forcefully overwrite existing installation"),
    ArgDef::new("no-save")
      .long("no-save")
      .set_true()
      .conflicts_with(&["entrypoint", "global"])
.help("Install the package(s) without adding them to the configuration file."),
    ArgDef::new("entrypoint")
      .short('e')
      .long("entrypoint")
      .set_true()
      .conflicts_with(&["global"])
.help("Install dependents of the specified entrypoint(s)"),
    ArgDef::new("compile")
      .long("compile")
      .set_true()
      .requires(&["global"])
.help("Install the script as a compiled executable"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
      .conflicts_with(&["global"])
.help("Install only updating the lockfile"),
    ArgDef::new("yes")
      .short('y')
      .long("yes")
      .set_true()
      .conflicts_with(&["global"])
.help("Approve changes to the extensions and isolate rules declared in ende.json (their source, manifest or grant) without asking. With --entrypoint, also the isolate entries the entrypoints import"),
    ArgDef::new("save-exact")
      .long("save-exact")
      .long_aliases(&["exact"])
      .set_true()
      .conflicts_with(&["entrypoint", "global"])
.help("Save exact version without the caret (^)"),
    ArgDef::new("unscoped")
      .long("unscoped")
      .set_true()
      .conflicts_with(&["entrypoint", "global"])
.help("Use the package name without its scope as the alias (ex. `jsr:@david/jsonc-morph` is added as `jsonc-morph`). Packages given an explicit alias are unaffected."),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Set type-checking behavior. This subcommand type-checks local modules by default, so passing --check is redundant; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: false,
};

pub static UNINSTALL_SUBCOMMAND: CommandDef = CommandDef {
  name: "uninstall",
  about: "Uninstalls a dependency or an executable script in the installation root's bin directory",
  examples: &[
    Example {
      about: "Remove a dependency (in a project)",
      command: "ende uninstall @ende/path",
    },
    Example {
      about: "Remove a tool installed with -g",
      command: "ende uninstall -g file-server",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/uninstall/"),
  aliases: &[],
  args: &[
    ArgDef::new("packages")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required(),
    ArgDef::new("global")
      .short('g')
      .long("global")
      .set_true()
      .help("Remove globally installed packages or modules"),
    ArgDef::new("root")
      .long("root")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["global"])
      .help("Installation root"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
      .help("Install only updating the lockfile"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static TYPES_SUBCOMMAND: CommandDef = CommandDef {
  name: "types",
  about: "Print runtime TypeScript declarations",
  examples: &[Example {
    about: "Write Ende's type declarations to a file",
    command: "ende types > ende.d.ts",
  }],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/types/"),
  aliases: &[],
  args: &[],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static COMPLETIONS_SUBCOMMAND: CommandDef = CommandDef {
  name: "completions",
  about: "Generate shell completions",
  examples: &[
    Example {
      about: "Write zsh completions to a file",
      command: "ende completions zsh > _ende",
    },
    Example {
      about: "Load bash completions in this shell",
      command: "source <(ende completions bash)",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/completions/"),
  aliases: &[],
  args: &[
    ArgDef::new("shell")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(&[
        "bash",
        "fish",
        "powershell",
        "zsh",
        "fig",
      ])),
    ArgDef::new("dynamic").long("dynamic").set_true()
.help("Generate dynamic completions for the given shell (unstable), currently this only provides available tasks for `ende task`."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

static INIT_FLAGS: &[ArgDef] = &[
  ArgDef::new("lib")
    .long("lib")
    .set_true()
    .help("Generate an example library project"),
  ArgDef::new("serve")
    .long("serve")
    .set_true()
    .conflicts_with(&["lib"])
    .help("Generate an example project for `ende serve`"),
  ArgDef::new("jsr")
    .long("jsr")
    .set_true()
    .conflicts_with(&["lib", "serve", "empty"])
    .help("Generate a project from a JSR package"),
  ArgDef::new("empty")
    .long("empty")
    .set_true()
    .conflicts_with(&["lib", "serve", "jsr"])
    .help("Generate a minimal project with just main.ts and ende.json"),
  ArgDef::new("yes")
    .short('y')
    .long("yes")
    .set_true()
    .help("Bypass the prompt and run with full permissions"),
];

/// (Ende only.) What may follow `ende init <DIR>`: init's own flags and the
/// global ones, so `ende init app -h` shows help and `ende init app --bogus`
/// is an error. (Without --jsr nothing after the folder is passed on.)
pub static INIT_AFTER_DIR: CommandDef = CommandDef {
  name: "init",
  about: "",
  examples: &[],
  docs: None,
  aliases: &[],
  args: &[],
  arg_groups: &[
    INIT_FLAGS,
    GLOBAL_ARGS,
    UNSTABLE_DEPRECATED_ARG,
    UNSTABLE_FEATURE_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static INIT_SUBCOMMAND: CommandDef = CommandDef {
  name: "init",
  about: "Initialize a new project",
  examples: &[
    Example {
      about: "Start a project in this folder",
      command: "ende init",
    },
    Example {
      about: "Start a project in a new folder",
      command: "ende init my_project",
    },
    Example {
      about: "Start a library project",
      command: "ende init --lib",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/init/"),
  aliases: &[],
  args: &[
    // The folder, or with --jsr the package and the arguments for its
    // initializer. (Ende only.) After the folder, `convert` parses init's
    // own flags again (see `INIT_AFTER_DIR`).
    ArgDef::new("args")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .trailing(),
  ],
  arg_groups: &[INIT_FLAGS, UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: false,
};

pub static CREATE_SUBCOMMAND: CommandDef = CommandDef {
  name: "create",
  about: "Create a project from a template",
  examples: &[
    Example {
      about: "Create a project from a JSR template (network)",
      command: "ende create jsr:@my-scope/my-template",
    },
    Example {
      about: "Pass arguments to the template (network)",
      command: "ende create jsr:@my-scope/my-template -- --force",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/create/"),
  aliases: &[],
  args: &[
    ArgDef::new("package")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .required(),
    // Extra package args are only accepted after `--` (clap's `last(true)`)
    // and land in `result.trailing`.
    ArgDef::new("jsr")
      .long("jsr")
      .set_true()
      .help("Treat unprefixed package names as JSR packages"),
    ArgDef::new("yes")
      .short('y')
      .long("yes")
      .set_true()
      .help("Bypass the prompt and run with full permissions"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static PUBLISH_SUBCOMMAND: CommandDef = CommandDef {
  name: "publish",
  about: "Publish the current working directory's package or workspace",
  examples: &[
    Example {
      about: "Check the package without publishing it (network, in a project)",
      command: "ende publish --dry-run",
    },
    Example {
      about: "Publish the package to JSR (network, in a project)",
      command: "ende publish",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/publish/"),
  aliases: &[],
  args: &[
    ArgDef::new("token")
      .long("token")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      // (Ende only.)
      .value_name("TOKEN")
      .conflicts_with(&["token-file"])
// (Ende only.) A token in argv can be read by other processes.
.help("The API token to use when publishing; `-` reads it from stdin. Other processes on this machine can read a token given here, so prefer --token-file or ENDE_PUBLISH_TOKEN. If none is given, interactive authentication is used"),
    // (Ende only.)
    ArgDef::new("token-file")
      .long("token-file")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_name("PATH")
      .help("Read the API token to use when publishing from this file"),
    ArgDef::new("dry-run")
      // (Ende only.) `-n` is --dry-run wherever there is one.
      .short('n')
      .long("dry-run")
      .set_true()
.help("Prepare the package for publishing performing all checks and validations without uploading"),
    ArgDef::new("allow-slow-types")
      .long("allow-slow-types")
      .set_true()
.help("Allow publishing with slow types"),
    ArgDef::new("allow-dirty").long("allow-dirty").set_true()
.help("Allow publishing if the repository has uncommitted changed"),
    ArgDef::new("no-provenance")
      .long("no-provenance")
      .set_true()
.help("Disable provenance attestation.\n  Enabled by default on Github actions, publicly links the package to where it was built and published from."),
    ArgDef::new("set-version")
      .long("set-version")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Set version for a package to be published.\n  This flag can be used while publishing individual packages and cannot be used in a workspace."),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Set type-checking behavior. This subcommand type-checks local modules by default, so passing --check is redundant; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static ADD_SUBCOMMAND: CommandDef = CommandDef {
  name: "add",
  about: "Add dependencies",
  examples: &[
    Example {
      about: "Add a package from JSR (network)",
      command: "ende add jsr:@ende/path",
    },
    Example {
      about: "Add an exact version, without the caret (network)",
      command: "ende add --save-exact jsr:@ende/path@1.0.0",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/add/"),
  aliases: &[],
  args: &[
    ArgDef::new("packages")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required()
.help("List of packages to add"),
    ArgDef::new("no-save")
      .long("no-save")
      .set_true()
.help("Install the package(s) without adding them to the configuration file."),
    ArgDef::new("save-exact")
      .long("save-exact")
      .long_aliases(&["exact"])
      .set_true()
.help("Save exact version without the caret (^)"),
    ArgDef::new("unscoped").long("unscoped").set_true()
.help("Use the package name without its scope as the alias (ex. `jsr:@david/jsonc-morph` is added as `jsonc-morph`). Packages given an explicit alias are unaffected."),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
.help("Install only updating the lockfile"),
    ArgDef::new("allow-import")
      .short('I')
      .long("allow-import")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Allow importing from remote hosts. Optionally specify allowed IP addresses and host names, with ports as necessary. Default value: jsr.io:443,esm.sh:443,raw.esm.sh:443,cdn.jsdelivr.net:443,raw.githubusercontent.com:443,gist.githubusercontent.com:443"),
    ArgDef::new("deny-import")
      .long("deny-import")
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .require_equals()
      .value_delimiter(',')
.help("Deny importing from remote hosts. Optionally specify denied IP addresses and host names, with ports as necessary."),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static REMOVE_SUBCOMMAND: CommandDef = CommandDef {
  name: "remove",
  about: "Remove dependencies",
  examples: &[Example {
    about: "Remove a dependency (in a project)",
    command: "ende remove @ende/path",
  }],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/remove/"),
  aliases: &["rm"],
  args: &[
    ArgDef::new("packages")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required()
      .help("List of packages to remove"),
    ArgDef::new("global")
      .short('g')
      .long("global")
      .set_true()
      .help("Remove globally installed package or module"),
    ArgDef::new("root")
      .long("root")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .requires(&["global"])
      .help("Installation root"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
      .conflicts_with(&["global"])
      .help("Install only updating the lockfile"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static OUTDATED_SUBCOMMAND: CommandDef = CommandDef {
  name: "outdated",
  about: "Find outdated dependencies",
  examples: &[
    Example {
      about: "List the dependencies that have newer versions (network, in a project)",
      command: "ende outdated",
    },
    Example {
      about: "Update them to the latest versions (network, in a project)",
      command: "ende outdated --update --latest",
    },
    Example {
      about: "Include every workspace member (network, in a project)",
      command: "ende outdated -r",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/outdated/"),
  aliases: &[],
  args: &[
    ArgDef::new("filters")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
.help("Filters selecting which packages to act on. Can include wildcards (*) to match multiple packages. If a version requirement is specified, the matching packages will be updated to the given requirement."),
    ArgDef::new("recursive")
      .short('r')
      .long("recursive")
      .set_true()
.help("Include all workspace members"),
    ArgDef::new("compatible").long("compatible").set_true()
.help("Only consider versions that satisfy semver requirements"),
    // (Ende only.) `-u` is `ende test --update-snapshots`, and `ende update`
    // does this; `-u` still works here, with a warning, for a release.
    ArgDef::new("update").long("update").deprecated_short('u').set_true()
.help("Update dependency versions"),
    ArgDef::new("latest")
      .long("latest")
      .set_true()
      .conflicts_with(&["compatible"])
.help("Consider the latest version, regardless of semver constraints"),
    ArgDef::new("interactive")
      .short('i')
      .long("interactive")
      .set_true()
      .requires(&["update"])
.help("Interactively select which dependencies to update"),
    // (Ende only.)
    ArgDef::new("json")
      .long("json")
      .set_true()
      .conflicts_with(&["update", "plain"])
      .help("Print the outdated dependencies as versioned JSON on stdout (the installed version is `resolved`)"),
    ArgDef::new("plain")
      .long("plain")
      .set_true()
      .conflicts_with(&["update"])
      .help("Print one dependency per line, tab-separated, with no table or colour"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
.help("Install only updating the lockfile"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static UPDATE_SUBCOMMAND: CommandDef = CommandDef {
  name: "update",
  about: "Update outdated dependencies",
  examples: &[
    Example {
      about: "Update the dependencies within their version ranges (network, in a project)",
      command: "ende update",
    },
    Example {
      about: "Update one package to its latest version (network, in a project)",
      command: "ende update --latest @ende/path",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/update/"),
  aliases: &[],
  args: &[
    ArgDef::new("filters")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
.help("Filters selecting which packages to act on. Can include wildcards (*) to match multiple packages. If a version requirement is specified, the matching packages will be updated to the given requirement."),
    ArgDef::new("recursive")
      .short('r')
      .long("recursive")
      .set_true()
.help("Include all workspace members"),
    ArgDef::new("latest").long("latest").set_true()
.help("Consider the latest version, regardless of semver constraints"),
    ArgDef::new("compatible").long("compatible").set_true()
.help("Only consider versions that satisfy semver requirements"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
.help("Install only updating the lockfile"),
    ArgDef::new("interactive")
      .short('i')
      .long("interactive")
      .set_true()
.help("Interactively select which dependencies to update"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, COMPILE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static CLEAN_SUBCOMMAND: CommandDef = CommandDef {
  name: "clean",
  about: "Remove the cache directory",
  examples: &[
    Example {
      about: "Remove Ende's cache folder",
      command: "ende clean",
    },
    Example {
      about: "List what would be removed",
      command: "ende clean --dry-run",
    },
    Example {
      about: "Keep what a file needs",
      command: "ende clean --except main.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/clean/"),
  aliases: &[],
  args: &[
    ArgDef::new("except-paths")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      // (Ende only.) A name users know.
      .value_name("PATHS"),
    ArgDef::new("except")
      .long("except")
      // (Ende only.) `-e` is `ende install --entrypoint`; it still works
      // here, with a warning, for a release.
      .deprecated_short('e')
      .set_true()
      .help("Retain cache data needed by the given files"),
    ArgDef::new("dry-run")
      // (Ende only.) `-n` is --dry-run wherever there is one.
      .short('n')
      .long("dry-run")
      .set_true()
      .help("Show what would be removed without performing any actions"),
    ArgDef::new("vendor")
      .long("vendor")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Bool)
      .help("Toggles local vendor folder usage for remote modules"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static LIST_SUBCOMMAND: CommandDef = CommandDef {
  name: "list",
  about: "List the dependencies declared in ende.json",
  examples: &[
    Example {
      about: "List the dependencies (in a project)",
      command: "ende list",
    },
    Example {
      about: "Show two levels of the tree (in a project)",
      command: "ende list --depth 2",
    },
    Example {
      about: "List only some packages (in a project)",
      command: "ende list \"@ende/*\"",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/list/"),
  aliases: &[],
  args: &[
    ArgDef::new("filters")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
.help("Filters selecting which packages to list. Can include wildcards (*) to match multiple packages, and a leading '!' to exclude."),
    ArgDef::new("depth")
      .long("depth")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::U16)
.help("Maximum depth of the dependency tree to display (0 = direct dependencies only)"),
    ArgDef::new("recursive")
      .long("recursive")
      .short('r')
      .set_true()
.help("Include all workspace members"),
    // (Ende only.)
    ArgDef::new("json")
      .long("json")
      .set_true()
      .conflicts_with(&["plain"])
      .help("Print the dependencies as versioned JSON on stdout"),
    ArgDef::new("plain")
      .long("plain")
      .set_true()
      .help("Print one package per line, with no table or colour: package, required version, resolved version, alias and its path from the direct dependency, tab-separated (`-` when there's none)"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static LSP_SUBCOMMAND: CommandDef = CommandDef {
  name: "lsp",
  about: "Start the language server",
  examples: &[Example {
    about: "Start the language server (editors do this for you)",
    command: "ende lsp",
  }],
  docs: Some("https://docs.ende.sh/go/lsp"),
  aliases: &[],
  args: &[],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static VENDOR_SUBCOMMAND: CommandDef = CommandDef {
  name: "vendor",
  about: "`ende vendor` was removed.\n\nSee the Migration Guide for migration instructions: https://docs.ende.sh/runtime/manual/advanced/migrate_deprecations",
  examples: &[],
  docs: None,
  aliases: &[],
  args: &[
    ArgDef::new("help")
      .short('h')
      .long("help")
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_name("CONTEXT")
      .help("[possible values: unstable, full]"),
    ArgDef::new("quiet")
      .short('q')
      .long("quiet")
      .set_true()
      .help("Suppress diagnostic output")
.help("Suppress diagnostic output"),
    ArgDef::new("unstable")
      .long("unstable")
      .set_true()
      .help("The `--unstable` flag has been deprecated. Use granular `--unstable-*` flags instead\nTo view the list of individual unstable feature flags, run this command again with --help=unstable")
.help("The `--unstable` flag has been deprecated. Use granular `--unstable-*` flags instead\n  To view the list of individual unstable feature flags, run this command again with --help=unstable"),
  ],
  arg_groups: &[UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static X_SUBCOMMAND: CommandDef = CommandDef {
  name: "x",
  about: "Run a package from JSR or a URL, like npx",
  examples: &[
    Example {
      about: "Run a package from JSR (network)",
      command: "ende x jsr:@ende/http/file-server",
    },
    Example {
      about: "Run it with all permissions (network)",
      command: "ende x -A jsr:@ende/http/file-server .",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/x/"),
  aliases: &[],
  args: &[
    ArgDef::new("script_arg")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      .trailing()
      // (Ende only.) The package, then its arguments. `--install-alias`
      // excludes it, and so waives it.
      .value_name("PACKAGE")
      .required()
      .needs("a JSR package or a URL to run")
.help("Script arg"),
    ArgDef::new("yes")
      .short('y')
      .long("yes")
      .set_true()
      .conflicts_with(&["install-alias"])
.help("Assume confirmation for all prompts"),
    ArgDef::new("package")
      // (Ende only.) `-p` is `ende eval --print`; it still works here, with
      // a warning, for a release.
      .deprecated_short('p')
      .long("package")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .conflicts_with(&["install-alias"])
.help("Package to install (use when the binary name differs from the package name)"),
    ArgDef::new("install-alias")
      .long("install-alias")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .default_value("dx")
      .conflicts_with(&["script_arg"])
.help("Creates a dx alias (or one with the given name, e.g. endex or dnx) so you can run dx <command> instead of ende x <command>"),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Enable type-checking. This subcommand does not type-check by default; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("env-file")
      .long("env-file")
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    COMPILE_ARGS,
    PERMISSION_ARGS,
    RUNTIME_MISC_ARGS,
    INSPECT_ARGS,
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: false,
};

pub static JSON_REFERENCE_SUBCOMMAND: CommandDef = CommandDef {
  name: "json_reference",
  about: "",
  examples: &[],
  docs: None,
  aliases: &[],
  args: &[],
  arg_groups: &[],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static HELP_SUBCOMMAND: CommandDef = CommandDef {
  name: "help",
  about: "Show help for a command",
  examples: &[Example {
    about: "Show the help for a command",
    command: "ende help fmt",
  }],
  docs: None,
  aliases: &[],
  args: &[ArgDef::new("subcommand")
    .positional()
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    // (Ende only.) A name users know.
    .value_name("COMMAND")],
  arg_groups: &[],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

// ============================================================
// Root command
// ============================================================

pub static GLOBAL_ARGS: &[ArgDef] = &[
  ArgDef::new("env-file")
    .long("env-file")
    .long_aliases(&["env"])
    .action(ArgAction::Append)
    .num_args(NumArgs::Optional)
    .require_equals()
    .global()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ArgDef::new("help")
    .short('h')
    .long("help")
    .action(ArgAction::Append)
    .num_args(NumArgs::Optional)
    .require_equals()
    .value_name("CONTEXT")
    .global()
    // (Ende only.)
.help("Print help. --help=unstable also lists the --unstable-* flags; --help=full lists every flag"),
  ArgDef::new("version")
    .short('V')
    .long("version")
    .set_true()
    .short_aliases(&['v'])
    .global()
.help("Print version"),
  ArgDef::new("log-level")
    .short('L')
    .long("log-level")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_name("LEVEL")
    .value_parser(ValueParser::Choices(&["trace", "debug", "info"]))
    .global()
.help("Set log level"),
  ArgDef::new("quiet")
    .short('q')
    .long("quiet")
    .set_true()
    .global()
.help("Suppress diagnostic output"),
  // (Ende only.)
  ArgDef::new("no-color")
    .long("no-color")
    .set_true()
    .global()
.help("Turn off colored output, even with FORCE_COLOR set (as ENDE_NO_COLOR does). NO_COLOR and FORCE_COLOR=0 also turn it off, but FORCE_COLOR wins over NO_COLOR"),
  // (Ende only.)
  ArgDef::new("http-timeout")
    .long("http-timeout")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_parser(ValueParser::U64)
    .value_name("SECONDS")
    .global()
.help("How long to wait on a server when fetching modules and packages: to connect, and for each piece of data (not the whole download). 0 waits forever. Defaults to 30 seconds to connect and 60 for data (also set by ENDE_HTTP_TIMEOUT)"),
];

pub static DESKTOP_SUBCOMMAND: CommandDef = CommandDef {
  name: "desktop",
  about: "Compile a script into a desktop application",
  examples: &[
    Example {
      about: "Package a desktop app for this platform (network)",
      command: "ende desktop main.ts",
    },
    Example {
      about: "Run it, updating or restarting it when its code changes (network)",
      command: "ende desktop --hmr main.ts",
    },
    Example {
      about: "Package it as a macOS disk image (network)",
      command: "ende desktop -o MyApp.dmg main.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/go/desktop"),
  aliases: &[],
  args: &[
    ArgDef::new("script_arg")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::ZeroOrMore)
      // (Ende only.) Required, but the CLI checks it, to tell a folder from
      // a file.
      .value_name("SCRIPT")
      .required_by_command()
.help("Script arg"),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Set type-checking behavior. This subcommand type-checks local modules by default, so passing --check is redundant; pass --check=all to also type-check remote modules. Alternatively, use the 'ende check' subcommand."),
    ArgDef::new("inspect-renderer")
      .long("inspect-renderer")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .default_value("127.0.0.1:0")
.help("Override the CEF renderer debugger listen address; defaults to an auto-allocated port"),
    ArgDef::new("include")
      .long("include")
      .action(ArgAction::Append)
      .num_args(NumArgs::Exact(1))
.help("Includes an additional module or file/directory in the compiled executable.\n  Use this flag if a dynamically imported module or a web worker main module\n  fails to load in the executable or to embed a file or directory in the executable.\n  This flag can be passed multiple times, to include multiple additional modules."),
    ArgDef::new("exclude")
      .long("exclude")
      .action(ArgAction::Append)
      .num_args(NumArgs::Exact(1))
.help("Excludes a file/directory in the compiled executable.\n  Use this flag to exclude a specific file or directory within the included files."),
    ArgDef::new("output")
      .short('o')
      .long("output")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Output path (e.g. MyApp.app, MyApp.dmg, MyApp.AppImage, MyApp.deb, MyApp.rpm, MyApp.msi). An .msi upgrades an installed copy only if its ende.json `version` is higher, so bump it for every MSI release: a rebuild of the same version installs as a repair"),
    ArgDef::new("target")
      .long("target")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(SUPPORTED_OS))
.help("Target OS architecture"),
    ArgDef::new("no-code-cache")
      .long("no-code-cache")
      .set_true()
.help("Disable V8 code cache feature"),
    ArgDef::new("icon")
      .long("icon")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Set the application icon (.ico on Windows, .icns or .png on macOS)"),
    ArgDef::new("hmr").long("hmr").set_true()
.help("Run the desktop app, and when code it has loaded changes, replace the changed modules in the running app, if it accepts that with import.meta.hot, as in Vite. Otherwise the app is rebuilt and restarted"),
    ArgDef::new("backend")
      .long("backend")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(&["webview", "cef", "raw"]))
.help("Backend to use for the desktop app"),
    ArgDef::new("engine")
      .long("engine")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(&["v8", "quickjs"]))
      .help(
        "JS engine the desktop binary runs on (quickjs is smaller and experimental, and does not receive the same security updates as v8)",
      ),
    ArgDef::new("all-targets").long("all-targets").set_true()
.help("Build for all supported target platforms"),
    ArgDef::new("compress")
      .long("compress")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .default_value("xz")
      .value_parser(ValueParser::Choices(&["xz", "lzma", "zstd"]))
.help("Make the packaged app self-extracting: the payload is compressed inside the app and unpacked on first launch. Off by default. Defaults to xz (decompressed by the system `tar` everywhere); zstd is smaller/faster but needs the `zstd` tool at runtime."),
    ArgDef::new("ext")
      .long("ext")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .value_parser(ValueParser::Choices(EXECUTABLE_EXTS))
.help("Set content type of the supplied file"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
    INSPECT_ARGS,
    RUNTIME_MISC_ARGS,
    CPU_PROF_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: true,
  keep_double_dash: true,
};

pub static CI_SUBCOMMAND: CommandDef = CommandDef {
  name: "ci",
  about: "Install dependencies from a lockfile in a frozen state",
  examples: &[
    Example {
      about: "Install exactly what ende.lock records (network, in a project)",
      command: "ende ci",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/ci/"),
  aliases: &[],
  args: &[
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static BUMP_VERSION_SUBCOMMAND: CommandDef = CommandDef {
  name: "bump-version",
  about: "Update version in the configuration file",
  examples: &[
    Example {
      about: "Bump the patch version (in a project)",
      command: "ende bump-version patch",
    },
    Example {
      about: "Show the change without writing it (in a project)",
      command: "ende bump-version --dry-run minor",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/bump_version/"),
  aliases: &[],
  args: &[
    ArgDef::new("increment")
      .positional()
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
.help("Version increment type"),
    ArgDef::new("workspace")
      .long("workspace")
      .short('w')
      .set_true()
.help("Bump every package in the workspace (auto-detected at the workspace root)"),
    ArgDef::new("no-workspace").long("no-workspace").set_true()
.help("Disable workspace mode and only bump the ende.json in the current directory"),
    ArgDef::new("dry-run")
      // (Ende only.) `-n` is --dry-run wherever there is one.
      .short('n')
      .long("dry-run")
      .set_true()
.help("Print the planned changes without writing any files"),
    ArgDef::new("start")
      .long("start")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("[conventional-commits mode] Git ref to start from. Default: latest tag (git describe --tags --abbrev=0)"),
    ArgDef::new("base")
      .long("base")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("[conventional-commits mode] Git ref to compare against. Default: current branch"),
    ArgDef::new("import-map")
      .long("import-map")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("Path to the import map to rewrite jsr: version constraints in. Defaults to the root ende.json (or its importMap target)"),
    ArgDef::new("release-notes")
      .long("release-notes")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
.help("[conventional-commits mode] Path to the release notes file to prepend. Default: Releases.md"),
    ArgDef::new("config")
      .short('c')
      .long("config")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .conflicts_with(&["workspace"])
.help("Explicit path to the configuration file to bump.\n  When set, single-file mode is forced (workspace auto-detection is\n  bypassed)."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static TRANSPILE_SUBCOMMAND: CommandDef = CommandDef {
  name: "transpile",
  about: "Transpile TypeScript/JSX/TSX files to JavaScript",
  examples: &[
    Example {
      about: "Transpile one file",
      command: "ende transpile main.ts -o dist/main.js",
    },
    Example {
      about: "Transpile several files into a folder",
      command: "ende transpile src/main.ts src/util.ts --outdir dist",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/transpile/"),
  aliases: &[],
  args: &[
    ArgDef::new("file")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required()
      // (Ende only.) A name users know.
      .value_name("FILES"),
    ArgDef::new("output")
      .long("output")
      .short('o')
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .conflicts_with(&["outdir"])
      .help("Output file path (for single file transpilation)"),
    ArgDef::new("outdir")
      .long("outdir")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .help("Output directory for transpiled files"),
    ArgDef::new("source-map")
      .long("source-map")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(1))
      .default_value("none")
      .value_parser(ValueParser::Choices(&["none", "inline", "separate"]))
      // (Ende only.) The values are listed by the help.
      .help("Source map mode"),
    ArgDef::new("declaration")
      .long("declaration")
      .set_true()
      .help(
        "Generate .d.ts declaration files (requires type-checking via tsc)",
      ),
    ArgDef::new("check")
      .long("check")
      .action(ArgAction::Set)
      .num_args(NumArgs::Optional)
      .require_equals()
      .value_parser(ValueParser::Choices(&["all"]))
.help("Type-check before writing any output. This subcommand does not type-check by default (--declaration does); pass --check=all to also type-check remote modules."),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG,
    UNSTABLE_FEATURE_ARGS,
    COMPILE_ARGS,
    // (Ende only.) For the modules --check and --declaration load.
    IMPORT_PERMISSION_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static WHY_SUBCOMMAND: CommandDef = CommandDef {
  name: "why",
  about: "Show why a package is installed",
  examples: &[
    Example {
      about: "Show what depends on a package (in a project)",
      command: "ende why @ende/path",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/why/"),
  aliases: &[],
  args: &[
    ArgDef::new("package").positional().required()
.help("The package name (and optional version) to explain"),
    // (Ende only.)
    ArgDef::new("json")
      .long("json")
      .set_true()
      .conflicts_with(&["plain"])
      .help("Print the dependency paths as versioned JSON on stdout"),
    ArgDef::new("plain")
      .long("plain")
      .set_true()
      .help("Print one dependency path per line, with no colour: the package (`jsr:<name>@<version>`), a tab, then the path to it from a direct dependency"),
    ArgDef::new("env-file")
      .long("env-file")
      .long_aliases(&["env"])
      .action(ArgAction::Append)
      .num_args(NumArgs::Optional)
      .require_equals()
.help("Load environment variables from local file\n  Only the first environment variable with a given key is used.\n  Existing process environment variables are not overwritten, so if variables with the same names already exist in the environment, their values will be preserved.\n  Where multiple declarations for the same environment variable exist in your .env file, the first one encountered is applied. This is determined by the order of the files you pass as arguments."),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, LOCK_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

// (Ende only.) A report of which dependencies run sandboxed and what each
// may do. It was `audit` (upstream's was npm's vulnerability audit), which
// stays as an alias that warns for a release.
pub static GRANTS_SUBCOMMAND: CommandDef = CommandDef {
  name: "grants",
  about: "Show which dependencies run sandboxed and what each may do\n\nThe approval shown for each rule is judged with the permission flags you pass to this command, so pass the same ones as `ende run`.",
  examples: &[
    Example {
      about: "Show what each sandboxed dependency may do",
      command: "ende grants main.ts",
    },
    Example {
      about: "Judge the rules with the flags you run with",
      command: "ende grants --allow-net main.ts",
    },
    Example {
      about: "Print the report as JSON",
      command: "ende grants --json main.ts",
    },
  ],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/grants/"),
  aliases: &["audit"],
  args: &[
    ArgDef::new("files")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required()
      .help("The entry modules whose module graph to report on"),
    ArgDef::new("json")
      .long("json")
      .set_true()
      .help("Output the report in JSON format"),
  ],
  arg_groups: &[
    UNSTABLE_DEPRECATED_ARG,
    UNSTABLE_FEATURE_ARGS,
    PERMISSION_ARGS,
    COMPILE_ARGS,
  ],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static LINK_SUBCOMMAND: CommandDef = CommandDef {
  name: "link",
  about: "Link a local JSR package into the current project for development",
  examples: &[Example {
    about: "Use a local copy of a JSR package (in a project)",
    command: "ende link ../my-local-pkg",
  }],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/link/"),
  aliases: &[],
  args: &[
    ArgDef::new("paths")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required()
      .help("Paths to local package directories to link"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
      .help("Install only updating the lockfile"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, LOCK_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static UNLINK_SUBCOMMAND: CommandDef = CommandDef {
  name: "unlink",
  about: "Remove a linked local package from the current project",
  examples: &[Example {
    about: "Stop using the local copy (in a project)",
    command: "ende unlink ../my-local-pkg",
  }],
  docs: Some("https://docs.ende.sh/runtime/reference/cli/unlink/"),
  aliases: &[],
  args: &[
    ArgDef::new("names_or_paths")
      .positional()
      .action(ArgAction::Append)
      .num_args(NumArgs::OneOrMore)
      .required()
      // (Ende only.) A name users know.
      .value_name("PACKAGES")
      .help("Linked package names or paths to remove"),
    ArgDef::new("lockfile-only")
      .long("lockfile-only")
      .set_true()
      .help("Install only updating the lockfile"),
  ],
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS, LOCK_ARGS],
  subcommands: &[],
  default_subcommand: None,
  trailing_var_arg: false,
  keep_double_dash: false,
};

pub static ENDE_ROOT: CommandDef = CommandDef {
  name: "ende",
  about: "A modern JavaScript and TypeScript runtime",
  examples: &[
    Example {
      about: "Run a program",
      command: "ende main.ts",
    },
    Example {
      about: "Run a task from ende.json (in a project)",
      command: "ende task dev",
    },
    Example {
      about: "Start a new project",
      command: "ende init my_project",
    },
  ],
  docs: None,
  aliases: &[],
  args: GLOBAL_ARGS,
  arg_groups: &[UNSTABLE_DEPRECATED_ARG, UNSTABLE_FEATURE_ARGS],
  subcommands: &[
    RUN_SUBCOMMAND,
    WATCH_SUBCOMMAND,
    SERVE_SUBCOMMAND,
    EVAL_SUBCOMMAND,
    FMT_SUBCOMMAND,
    LINT_SUBCOMMAND,
    TEST_SUBCOMMAND,
    UPGRADE_SUBCOMMAND,
    CACHE_SUBCOMMAND,
    CHECK_SUBCOMMAND,
    INFO_SUBCOMMAND,
    DOC_SUBCOMMAND,
    TASK_SUBCOMMAND,
    BENCH_SUBCOMMAND,
    COMPILE_SUBCOMMAND,
    COVERAGE_SUBCOMMAND,
    REPL_SUBCOMMAND,
    INSTALL_SUBCOMMAND,
    UNINSTALL_SUBCOMMAND,
    TYPES_SUBCOMMAND,
    COMPLETIONS_SUBCOMMAND,
    INIT_SUBCOMMAND,
    CREATE_SUBCOMMAND,
    PUBLISH_SUBCOMMAND,
    ADD_SUBCOMMAND,
    REMOVE_SUBCOMMAND,
    OUTDATED_SUBCOMMAND,
    UPDATE_SUBCOMMAND,
    CLEAN_SUBCOMMAND,
    LIST_SUBCOMMAND,
    LINK_SUBCOMMAND,
    UNLINK_SUBCOMMAND,
    LSP_SUBCOMMAND,
    VENDOR_SUBCOMMAND,
    WHY_SUBCOMMAND,
    GRANTS_SUBCOMMAND,
    TRANSPILE_SUBCOMMAND,
    BUMP_VERSION_SUBCOMMAND,
    CI_SUBCOMMAND,
    DESKTOP_SUBCOMMAND,
    X_SUBCOMMAND,
    JSON_REFERENCE_SUBCOMMAND,
    HELP_SUBCOMMAND,
  ],
  default_subcommand: Some("run"),
  trailing_var_arg: false,
  keep_double_dash: false,
};
