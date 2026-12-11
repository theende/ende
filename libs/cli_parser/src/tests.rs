// Copyright 2018-2026 the Deno authors. MIT license.
#![allow(
  clippy::useless_vec,
  reason = "svec! macro creates Vec<String> for test inputs"
)]
use pretty_assertions::assert_eq;

use crate::convert::flags_from_vec;
use crate::*;

/// Helper: create Vec<String> from string literals.
macro_rules! svec {
    ($($x:expr),* $(,)?) => {
        vec![$($x.to_string()),*]
    };
}

// ---- Static command definitions for tests ----
// These mirror a simplified version of Ende's CLI structure.

const GLOBAL_ARGS: &[ArgDef] = &[
  ArgDef::new("help")
    .short('h')
    .long("help")
    .set_true()
    .global(),
  ArgDef::new("version")
    .short('V')
    .long("version")
    .set_true()
    .short_aliases(&['v']),
  ArgDef::new("log-level")
    .short('L')
    .long("log-level")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .global(),
  ArgDef::new("quiet")
    .short('q')
    .long("quiet")
    .set_true()
    .global(),
];

const PERMISSION_ARGS: &[ArgDef] = &[
  ArgDef::new("allow-all")
    .short('A')
    .long("allow-all")
    .set_true(),
  ArgDef::new("allow-read")
    .short('R')
    .long("allow-read")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-read")
    .long("deny-read")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-write")
    .short('W')
    .long("allow-write")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-write")
    .long("deny-write")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-net")
    .short('N')
    .long("allow-net")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-net")
    .long("deny-net")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-env")
    .short('E')
    .long("allow-env")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-env")
    .long("deny-env")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-run")
    .long("allow-run")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-run")
    .long("deny-run")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-sys")
    .short('S')
    .long("allow-sys")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-sys")
    .long("deny-sys")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-ffi")
    .long("allow-ffi")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-ffi")
    .long("deny-ffi")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("allow-import")
    .short('I')
    .long("allow-import")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("deny-import")
    .long("deny-import")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("no-prompt").long("no-prompt").set_true(),
];

const COMPILE_ARGS: &[ArgDef] = &[
  ArgDef::new("no-check")
    .long("no-check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("import-map")
    .long("import-map")
    .long_aliases(&["importmap"])
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_name("FILE"),
  ArgDef::new("no-remote").long("no-remote").set_true(),
  ArgDef::new("no-npm").long("no-npm").set_true(),
  ArgDef::new("node-modules-dir")
    .long("node-modules-dir")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("config")
    .short('c')
    .long("config")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_name("FILE"),
  ArgDef::new("no-config").long("no-config").set_true(),
  ArgDef::new("reload")
    .short('r')
    .long("reload")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("lock")
    .long("lock")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("no-lock").long("no-lock").set_true(),
  ArgDef::new("cert")
    .long("cert")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .value_name("FILE"),
];

const RUN_ARGS: &[ArgDef] = &[
  ArgDef::new("script_arg")
    .positional()
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("check")
    .long("check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("watch")
    .long("watch")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("hmr")
    .long("hmr")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("watch-exclude")
    .long("watch-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("no-clear-screen")
    .long("no-clear-screen")
    .set_true(),
  ArgDef::new("ext")
    .long("ext")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("env-file")
    .long("env-file")
    .action(ArgAction::Append)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("no-code-cache")
    .long("no-code-cache")
    .set_true(),
  // inspect args
  ArgDef::new("inspect")
    .long("inspect")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-brk")
    .long("inspect-brk")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-wait")
    .long("inspect-wait")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  // runtime misc
  ArgDef::new("cached-only").long("cached-only").set_true(),
  ArgDef::new("location")
    .long("location")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("v8-flags")
    .long("v8-flags")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("seed")
    .long("seed")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("enable-testing-features")
    .long("enable-testing-features")
    .set_true()
    .hidden(),
  ArgDef::new("coverage")
    .long("coverage")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
];

const EVAL_ARGS: &[ArgDef] = &[
  ArgDef::new("code_arg")
    .positional()
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("print").short('p').long("print").set_true(),
  ArgDef::new("ext")
    .long("ext")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  // inspect args
  ArgDef::new("inspect")
    .long("inspect")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-brk")
    .long("inspect-brk")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-wait")
    .long("inspect-wait")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("v8-flags")
    .long("v8-flags")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("cached-only").long("cached-only").set_true(),
  ArgDef::new("location")
    .long("location")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("seed")
    .long("seed")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
];

const FMT_ARGS: &[ArgDef] = &[
  ArgDef::new("files")
    .positional()
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore),
  ArgDef::new("check").long("check").set_true(),
  ArgDef::new("watch")
    .long("watch")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("watch-exclude")
    .long("watch-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("no-clear-screen")
    .long("no-clear-screen")
    .set_true(),
  ArgDef::new("ext")
    .long("ext")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("ignore")
    .long("ignore")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("use-tabs")
    .long("use-tabs")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("line-width")
    .long("line-width")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("indent-width")
    .long("indent-width")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("single-quote")
    .long("single-quote")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("prose-wrap")
    .long("prose-wrap")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("no-semicolons")
    .long("no-semicolons")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("config")
    .short('c')
    .long("config")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("no-config").long("no-config").set_true(),
];

const TEST_ARGS: &[ArgDef] = &[
  ArgDef::new("files")
    .positional()
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore),
  ArgDef::new("doc").long("doc").set_true(),
  ArgDef::new("no-run").long("no-run").set_true(),
  ArgDef::new("coverage")
    .long("coverage")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("clean").long("clean").set_true(),
  ArgDef::new("fail-fast")
    .long("fail-fast")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("filter")
    .long("filter")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("shuffle")
    .long("shuffle")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("parallel").long("parallel").set_true(),
  ArgDef::new("trace-leaks").long("trace-leaks").set_true(),
  ArgDef::new("watch")
    .long("watch")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("watch-exclude")
    .long("watch-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("no-clear-screen")
    .long("no-clear-screen")
    .set_true(),
  ArgDef::new("reporter")
    .long("reporter")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("junit-path")
    .long("junit-path")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("hide-stacktraces")
    .long("hide-stacktraces")
    .set_true(),
  ArgDef::new("ignore")
    .long("ignore")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("enable-testing-features")
    .long("enable-testing-features")
    .set_true()
    .hidden(),
  // compile/runtime args needed by test
  ArgDef::new("no-check")
    .long("no-check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("config")
    .short('c')
    .long("config")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("no-config").long("no-config").set_true(),
  ArgDef::new("reload")
    .short('r')
    .long("reload")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("seed")
    .long("seed")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("v8-flags")
    .long("v8-flags")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("inspect")
    .long("inspect")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-brk")
    .long("inspect-brk")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
];

const UPGRADE_ARGS: &[ArgDef] = &[
  ArgDef::new("dry-run").long("dry-run").set_true(),
  ArgDef::new("force").short('f').long("force").set_true(),
  ArgDef::new("version")
    .long("version")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("output")
    .short('o')
    .long("output")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("version-positional")
    .positional()
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional),
];

const LINT_ARGS: &[ArgDef] = &[
  ArgDef::new("files")
    .positional()
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore),
  ArgDef::new("rules").long("rules").set_true(),
  ArgDef::new("fix").long("fix").set_true(),
  ArgDef::new("rules-tags")
    .long("rules-tags")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("rules-include")
    .long("rules-include")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("rules-exclude")
    .long("rules-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("json").long("json").set_true(),
  ArgDef::new("compact").long("compact").set_true(),
  ArgDef::new("ignore")
    .long("ignore")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("watch")
    .long("watch")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("watch-exclude")
    .long("watch-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("no-clear-screen")
    .long("no-clear-screen")
    .set_true(),
  ArgDef::new("config")
    .short('c')
    .long("config")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("no-config").long("no-config").set_true(),
];

const SERVE_ARGS: &[ArgDef] = &[
  ArgDef::new("script_arg")
    .positional()
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("port")
    .long("port")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .default_value("8000"),
  ArgDef::new("host")
    .long("host")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1))
    .default_value("0.0.0.0"),
  ArgDef::new("parallel").long("parallel").set_true(),
  ArgDef::new("watch")
    .long("watch")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("hmr")
    .long("hmr")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("watch-exclude")
    .long("watch-exclude")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("no-clear-screen")
    .long("no-clear-screen")
    .set_true(),
  ArgDef::new("check")
    .long("check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect")
    .long("inspect")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-brk")
    .long("inspect-brk")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("inspect-wait")
    .long("inspect-wait")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  // compile args
  ArgDef::new("no-check")
    .long("no-check")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("config")
    .short('c')
    .long("config")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("no-config").long("no-config").set_true(),
  ArgDef::new("reload")
    .short('r')
    .long("reload")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("lock")
    .long("lock")
    .action(ArgAction::Set)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("no-lock").long("no-lock").set_true(),
  ArgDef::new("cert")
    .long("cert")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("env-file")
    .long("env-file")
    .action(ArgAction::Append)
    .num_args(NumArgs::Optional)
    .require_equals(),
  ArgDef::new("no-code-cache")
    .long("no-code-cache")
    .set_true(),
  // runtime misc
  ArgDef::new("cached-only").long("cached-only").set_true(),
  ArgDef::new("location")
    .long("location")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
  ArgDef::new("v8-flags")
    .long("v8-flags")
    .action(ArgAction::Append)
    .num_args(NumArgs::ZeroOrMore)
    .require_equals()
    .value_delimiter(','),
  ArgDef::new("seed")
    .long("seed")
    .action(ArgAction::Set)
    .num_args(NumArgs::Exact(1)),
];

static TEST_ROOT: CommandDef = CommandDef {
  name: "ende",
  about: "A modern JavaScript and TypeScript runtime",
  examples: &[],
  docs: None,
  aliases: &[],
  args: GLOBAL_ARGS,
  arg_groups: &[],
  subcommands: &[
    CommandDef {
      name: "run",
      about: "Run a JavaScript or TypeScript program",
      examples: &[],
      docs: None,
      aliases: &[],
      args: RUN_ARGS,
      arg_groups: &[PERMISSION_ARGS, COMPILE_ARGS],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: true,
      keep_double_dash: true,
    },
    CommandDef {
      name: "serve",
      about: "Run a server",
      examples: &[],
      docs: None,
      aliases: &[],
      args: SERVE_ARGS,
      arg_groups: &[PERMISSION_ARGS],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: true,
      keep_double_dash: false,
    },
    CommandDef {
      name: "eval",
      about: "Evaluate a script",
      examples: &[],
      docs: None,
      aliases: &[],
      args: EVAL_ARGS,
      arg_groups: &[PERMISSION_ARGS, COMPILE_ARGS],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: true,
      keep_double_dash: false,
    },
    CommandDef {
      name: "fmt",
      about: "Format source files",
      examples: &[],
      docs: None,
      aliases: &[],
      args: FMT_ARGS,
      arg_groups: &[],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: false,
      keep_double_dash: false,
    },
    CommandDef {
      name: "lint",
      about: "Lint source files",
      examples: &[],
      docs: None,
      aliases: &[],
      args: LINT_ARGS,
      arg_groups: &[],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: false,
      keep_double_dash: false,
    },
    CommandDef {
      name: "test",
      about: "Run tests",
      examples: &[],
      docs: None,
      aliases: &[],
      args: TEST_ARGS,
      arg_groups: &[PERMISSION_ARGS],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: true,
      keep_double_dash: false,
    },
    CommandDef {
      name: "upgrade",
      about: "Upgrade ende executable",
      examples: &[],
      docs: None,
      aliases: &[],
      args: UPGRADE_ARGS,
      arg_groups: &[],
      subcommands: &[],
      default_subcommand: None,
      trailing_var_arg: false,
      keep_double_dash: false,
    },
  ],
  default_subcommand: Some("run"),
  trailing_var_arg: false,
  keep_double_dash: false,
};

// ---- Tests ----

#[test]
fn basic_run() {
  let r = parse(&TEST_ROOT, &svec!["ende", "run", "script.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("run"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
  assert!(!r.get_bool("allow-all"));
}

#[test]
fn run_with_allow_all() {
  let r = parse(&TEST_ROOT, &svec!["ende", "run", "-A", "script.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("run"));
  assert!(r.get_bool("allow-all"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn run_with_permission_values() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "run",
      "--allow-read=/etc,/var",
      "--allow-net=localhost:8080",
      "script.ts"
    ],
  )
  .unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("run"));
  assert_eq!(
    r.get_many("allow-read"),
    Some(vec!["/etc".to_string(), "/var".to_string()].as_slice())
  );
  assert_eq!(
    r.get_many("allow-net"),
    Some(vec!["localhost:8080".to_string()].as_slice())
  );
}

#[test]
fn run_with_bare_permission_flags() {
  // --allow-read without =value means "allow all reads"
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--allow-read", "--allow-write", "script.ts"],
  )
  .unwrap();
  assert!(r.get_bool("allow-read"));
  assert!(r.get_bool("allow-write"));
  // No values means unrestricted
  assert!(r.get_many("allow-read").unwrap().is_empty());
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn run_trailing_args() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "script.ts", "arg1", "--flag", "arg2"],
  )
  .unwrap();
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
  assert_eq!(r.trailing, vec!["arg1", "--flag", "arg2"]);
}

#[test]
fn run_double_dash_trailing() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "script.ts", "--", "arg1", "--flag"],
  )
  .unwrap();
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
  // After script_arg is consumed, the `--` separator is kept in the forwarded
  // trailing args to match clap's trailing-var-arg behavior.
  assert_eq!(r.trailing, vec!["--", "arg1", "--flag"]);
}

#[test]
fn run_double_dash_before_script() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "--", "-echo.ts", "arg1"]).unwrap();
  assert_eq!(r.get_one("script_arg"), Some("-echo.ts"));
  assert_eq!(r.trailing, vec!["arg1"]);
}

#[test]
fn run_double_dash_before_script_keeps_second_separator() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--", "-echo.ts", "--", "--flag"],
  )
  .unwrap();
  assert_eq!(r.get_one("script_arg"), Some("-echo.ts"));
  assert_eq!(r.trailing, vec!["--", "--flag"]);
}

#[test]
fn global_flags_before_subcommand() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "--log-level",
      "debug",
      "--quiet",
      "run",
      "script.ts"
    ],
  )
  .unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("run"));
  assert_eq!(r.get_one("log-level"), Some("debug"));
  assert!(r.get_bool("quiet"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn global_flags_after_subcommand() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "run",
      "--log-level",
      "debug",
      "--quiet",
      "script.ts"
    ],
  )
  .unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("run"));
  assert_eq!(r.get_one("log-level"), Some("debug"));
  assert!(r.get_bool("quiet"));
}

#[test]
fn upgrade_subcommand() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "upgrade", "--dry-run", "--force"],
  )
  .unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("upgrade"));
  assert!(r.get_bool("dry-run"));
  assert!(r.get_bool("force"));
}

#[test]
fn upgrade_with_positional() {
  let r = parse(&TEST_ROOT, &svec!["ende", "upgrade", "2026.10.14"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("upgrade"));
  assert_eq!(r.get_one("version-positional"), Some("2026.10.14"));
}

#[test]
fn run_reload() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "--reload", "script.ts"]).unwrap();
  assert!(r.get_bool("reload"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn run_reload_with_values() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "run",
      "--reload=http://example.com,http://foo.com",
      "script.ts"
    ],
  )
  .unwrap();
  assert!(r.get_bool("reload"));
  assert_eq!(
    r.get_many("reload"),
    Some(
      vec![
        "http://example.com".to_string(),
        "http://foo.com".to_string()
      ]
      .as_slice()
    )
  );
}

#[test]
fn run_watch() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "--watch", "script.ts"]).unwrap();
  assert!(r.get_bool("watch"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn run_watch_with_paths() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--watch=src/,lib/", "script.ts"],
  )
  .unwrap();
  assert!(r.get_bool("watch"));
  assert_eq!(
    r.get_many("watch"),
    Some(vec!["src/".to_string(), "lib/".to_string()].as_slice())
  );
}

#[test]
fn run_v8_flags() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "run",
      "--v8-flags=--max-old-space-size=4096,--expose-gc",
      "script.ts"
    ],
  )
  .unwrap();
  assert_eq!(
    r.get_many("v8-flags"),
    Some(
      vec![
        "--max-old-space-size=4096".to_string(),
        "--expose-gc".to_string()
      ]
      .as_slice()
    )
  );
}

#[test]
fn run_seed() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--seed", "42", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("seed"), Some("42"));
}

#[test]
fn run_config() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--config", "ende.json", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("config"), Some("ende.json"));
}

#[test]
fn run_config_short() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "-c", "ende.json", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("config"), Some("ende.json"));
}

#[test]
fn fmt_basic() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "fmt", "file1.ts", "file2.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("fmt"));
  assert_eq!(
    r.get_many("files"),
    Some(vec!["file1.ts".to_string(), "file2.ts".to_string()].as_slice())
  );
}

#[test]
fn fmt_check() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "fmt", "--check", "file.ts"]).unwrap();
  assert!(r.get_bool("check"));
}

#[test]
fn fmt_options() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "fmt",
      "--use-tabs",
      "--line-width",
      "120",
      "--indent-width",
      "4",
      "--single-quote",
      "--prose-wrap",
      "always",
      "--no-semicolons",
    ],
  )
  .unwrap();
  assert!(r.get_bool("use-tabs"));
  assert_eq!(r.get_one("line-width"), Some("120"));
  assert_eq!(r.get_one("indent-width"), Some("4"));
  assert!(r.get_bool("single-quote"));
  assert_eq!(r.get_one("prose-wrap"), Some("always"));
  assert!(r.get_bool("no-semicolons"));
}

#[test]
fn lint_basic() {
  let r = parse(&TEST_ROOT, &svec!["ende", "lint", "file.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("lint"));
  assert_eq!(
    r.get_many("files"),
    Some(vec!["file.ts".to_string()].as_slice())
  );
}

#[test]
fn lint_rules_include() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "lint", "--rules-include=no-var,no-eval"],
  )
  .unwrap();
  assert_eq!(
    r.get_many("rules-include"),
    Some(vec!["no-var".to_string(), "no-eval".to_string()].as_slice())
  );
}

#[test]
fn test_basic() {
  let r = parse(&TEST_ROOT, &svec!["ende", "test"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("test"));
}

#[test]
fn test_with_filter() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "test", "--filter", "my_test"]).unwrap();
  assert_eq!(r.get_one("filter"), Some("my_test"));
}

#[test]
fn test_fail_fast_no_value() {
  let r = parse(&TEST_ROOT, &svec!["ende", "test", "--fail-fast"]).unwrap();
  assert!(r.get_bool("fail-fast"));
  assert_eq!(r.get_one("fail-fast"), None);
}

#[test]
fn test_fail_fast_with_value() {
  let r = parse(&TEST_ROOT, &svec!["ende", "test", "--fail-fast=3"]).unwrap();
  assert!(r.get_bool("fail-fast"));
  assert_eq!(r.get_one("fail-fast"), Some("3"));
}

#[test]
fn test_shuffle_no_value() {
  let r = parse(&TEST_ROOT, &svec!["ende", "test", "--shuffle"]).unwrap();
  assert!(r.get_bool("shuffle"));
}

#[test]
fn test_shuffle_with_value() {
  let r = parse(&TEST_ROOT, &svec!["ende", "test", "--shuffle=42"]).unwrap();
  assert_eq!(r.get_one("shuffle"), Some("42"));
}

#[test]
fn test_reporter() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "test", "--reporter", "dot"]).unwrap();
  assert_eq!(r.get_one("reporter"), Some("dot"));
}

#[test]
fn test_watch() {
  let r = parse(&TEST_ROOT, &svec!["ende", "test", "--watch"]).unwrap();
  assert!(r.get_bool("watch"));
}

#[test]
fn test_watch_with_no_clear_screen() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "test", "--watch", "--no-clear-screen"],
  )
  .unwrap();
  assert!(r.get_bool("watch"));
  assert!(r.get_bool("no-clear-screen"));
}

#[test]
fn eval_basic() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "eval", "console.log('hello')"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("eval"));
  assert_eq!(r.get_one("code_arg"), Some("console.log('hello')"));
}

#[test]
fn eval_print() {
  let r = parse(&TEST_ROOT, &svec!["ende", "eval", "-p", "1+1"]).unwrap();
  assert!(r.get_bool("print"));
  assert_eq!(r.get_one("code_arg"), Some("1+1"));
}

#[test]
fn eval_double_dash_before_code() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "eval", "--", "-1; console.log(0)", "arg1"],
  )
  .unwrap();
  assert_eq!(r.get_one("code_arg"), Some("-1; console.log(0)"));
  assert_eq!(r.trailing, vec!["arg1"]);
}

#[test]
fn eval_double_dash_before_code_keeps_second_separator() {
  // Only the first `--` is special (mirrors clap): it was consumed to make
  // the positional literal, so a later `--` is forwarded as-is even though
  // eval strips the separator in `ende eval code -- a`.
  let r =
    parse(&TEST_ROOT, &svec!["ende", "eval", "--", "code", "--", "a"]).unwrap();
  assert_eq!(r.get_one("code_arg"), Some("code"));
  assert_eq!(r.trailing, vec!["--", "a"]);
}

#[test]
fn upgrade_double_dash_stays_trailing() {
  // Commands without trailing var args don't enter positional-only mode:
  // `--` still starts (unused) trailing args, as before.
  let r =
    parse(&TEST_ROOT, &svec!["ende", "upgrade", "--", "v1", "v2"]).unwrap();
  assert_eq!(r.get_one("version-positional"), None);
  assert_eq!(r.trailing, vec!["v1", "v2"]);
}

#[test]
fn test_double_dash_stays_trailing() {
  // Commands with a multi-value positional (test/bench) mirror clap's
  // `.last(true)`: args after `--` are script args, not files.
  let r =
    parse(&TEST_ROOT, &svec!["ende", "test", "--", "arg1", "--flag"]).unwrap();
  assert_eq!(r.get_many("files"), None);
  assert_eq!(r.trailing, vec!["arg1", "--flag"]);
}

#[test]
fn unknown_flag_error() {
  let err = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--unknown-flag", "script.ts"],
  )
  .unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
  assert!(err.message.contains("--unknown-flag"));
}

#[test]
fn unknown_flag_suggestion() {
  let err = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--alow-read", "script.ts"],
  )
  .unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
  assert!(err.suggestion.is_some());
  assert!(err.suggestion.unwrap().contains("--allow-read"));
}

#[test]
fn missing_value_error() {
  let err = parse(&TEST_ROOT, &svec!["ende", "run", "--seed"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::MissingValue);
}

// A flag that takes no value rejects one given with `=`, as clap did, rather
// than dropping it and setting the flag.
#[test]
fn a_bool_flag_rejects_an_inline_value() {
  for args in [
    svec!["ende", "run", "--allow-all=false", "x.ts"],
    svec!["ende", "run", "--allow-all=true", "x.ts"],
    svec!["ende", "run", "--allow-all=", "x.ts"],
    svec!["ende", "run", "--quiet=false", "x.ts"],
    svec!["ende", "--quiet=false", "run", "x.ts"],
  ] {
    let err = parse(&TEST_ROOT, &args).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::TooManyValues, "{args:?}");
    let (flag, value) = args.iter().find_map(|a| a.split_once('=')).unwrap();
    assert_eq!(
      err.message,
      format!(
        "unexpected value '{value}' for '{flag}' found; no more were expected"
      )
    );
  }
}

#[test]
fn count_and_valueless_flags_reject_an_inline_value() {
  static ARGS: &[ArgDef] = &[
    ArgDef::new("verbose")
      .short('v')
      .long("verbose")
      .action(ArgAction::Count),
    ArgDef::new("dry-run")
      .long("dry-run")
      .action(ArgAction::Set)
      .num_args(NumArgs::Exact(0)),
  ];
  static ROOT: CommandDef = CommandDef {
    args: ARGS,
    ..CommandDef::new("ende")
  };

  let r = parse(&ROOT, &svec!["ende", "--verbose", "-v", "--dry-run"]).unwrap();
  assert_eq!(r.get_count("verbose"), 2);
  assert!(r.get_bool("dry-run"));

  for (arg, flag) in [
    ("--verbose=2", "--verbose"),
    ("--dry-run=false", "--dry-run"),
  ] {
    let err = parse(&ROOT, &svec!["ende", arg]).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::TooManyValues, "{arg}");
    let value = arg.split_once('=').unwrap().1;
    assert_eq!(
      err.message,
      format!(
        "unexpected value '{value}' for '{flag}' found; no more were expected"
      )
    );
  }
}

#[test]
fn default_subcommand_run() {
  // `ende script.ts` parses with default subcommand args but subcommand is None
  // (the convert layer handles this as bare run)
  let r = parse(&TEST_ROOT, &svec!["ende", "script.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), None);
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn default_subcommand_with_flags() {
  // `ende -A script.ts` parses with default subcommand args but subcommand is None
  let r = parse(&TEST_ROOT, &svec!["ende", "-A", "script.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), None);
  assert!(r.get_bool("allow-all"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn default_subcommand_double_dash_before_script() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "--", "-echo.ts", "--", "--debug"],
  )
  .unwrap();
  assert_eq!(r.subcommand.as_deref(), None);
  assert_eq!(r.get_one("script_arg"), Some("-echo.ts"));
  assert_eq!(r.trailing, vec!["--", "--debug"]);
}

#[test]
fn default_subcommand_with_allow_read_values() {
  let r = parse(&TEST_ROOT, &svec!["ende", "--allow-read=/tmp", "script.ts"])
    .unwrap();
  assert_eq!(r.subcommand.as_deref(), None);
  assert_eq!(
    r.get_many("allow-read"),
    Some(vec!["/tmp".to_string()].as_slice())
  );
}

#[test]
fn combined_short_flags() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "-RWNE", "script.ts"]).unwrap();
  assert!(r.get_bool("allow-read"));
  assert!(r.get_bool("allow-write"));
  assert!(r.get_bool("allow-net"));
  assert!(r.get_bool("allow-env"));
}

#[test]
fn long_alias() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--importmap", "import_map.json", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("import-map"), Some("import_map.json"));
}

#[test]
fn serve_basic() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "serve", "--port", "3000", "server.ts"],
  )
  .unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("serve"));
  assert_eq!(r.get_one("port"), Some("3000"));
  assert_eq!(r.get_one("script_arg"), Some("server.ts"));
}

#[test]
fn serve_with_permissions() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "serve", "-A", "--port", "8080", "server.ts"],
  )
  .unwrap();
  assert!(r.get_bool("allow-all"));
  assert_eq!(r.get_one("port"), Some("8080"));
}

#[test]
fn run_inspect() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "--inspect", "script.ts"]).unwrap();
  assert!(r.get_bool("inspect"));
}

#[test]
fn run_inspect_with_port() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--inspect=127.0.0.1:9229", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("inspect"), Some("127.0.0.1:9229"));
}

#[test]
fn run_inspect_brk() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--inspect-brk", "script.ts"],
  )
  .unwrap();
  assert!(r.get_bool("inspect-brk"));
}

#[test]
fn no_check() {
  let r = parse(&TEST_ROOT, &svec!["ende", "run", "--no-check", "script.ts"])
    .unwrap();
  assert!(r.get_bool("no-check"));
}

#[test]
fn no_check_remote() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--no-check=remote", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("no-check"), Some("remote"));
}

#[test]
fn run_import_map() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "run",
      "--import-map",
      "import_map.json",
      "script.ts"
    ],
  )
  .unwrap();
  assert_eq!(r.get_one("import-map"), Some("import_map.json"));
}

#[test]
fn run_no_remote() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--no-remote", "script.ts"],
  )
  .unwrap();
  assert!(r.get_bool("no-remote"));
}

#[test]
fn run_lock() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--lock=lock.json", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("lock"), Some("lock.json"));
}

#[test]
fn run_lock_bare() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "--lock", "script.ts"]).unwrap();
  // --lock with require_equals and no = means present but no value
  assert!(r.get_bool("lock"));
  assert_eq!(r.get_one("lock"), None);
}

#[test]
fn run_no_lock() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "run", "--no-lock", "script.ts"]).unwrap();
  assert!(r.get_bool("no-lock"));
}

#[test]
fn watch_exclude() {
  let r = parse(
    &TEST_ROOT,
    &svec![
      "ende",
      "run",
      "--watch",
      "--watch-exclude=node_modules/,dist/",
      "script.ts"
    ],
  )
  .unwrap();
  assert!(r.get_bool("watch"));
  assert_eq!(
    r.get_many("watch-exclude"),
    Some(vec!["node_modules/".to_string(), "dist/".to_string()].as_slice())
  );
}

#[test]
fn test_with_allow_flags() {
  let r =
    parse(&TEST_ROOT, &svec!["ende", "test", "-A", "test_file.ts"]).unwrap();
  assert_eq!(r.subcommand.as_deref(), Some("test"));
  assert!(r.get_bool("allow-all"));
  assert_eq!(
    r.get_many("files"),
    Some(vec!["test_file.ts".to_string()].as_slice())
  );
}

#[test]
fn run_env_file() {
  let r = parse(&TEST_ROOT, &svec!["ende", "run", "--env-file", "script.ts"])
    .unwrap();
  assert!(r.get_bool("env-file"));
  assert_eq!(r.get_one("script_arg"), Some("script.ts"));
}

#[test]
fn run_env_file_with_value() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--env-file=.env.local", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("env-file"), Some(".env.local"));
}

#[test]
fn run_coverage() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--coverage=./cov", "script.ts"],
  )
  .unwrap();
  assert_eq!(r.get_one("coverage"), Some("./cov"));
}

#[test]
fn run_no_config() {
  let r = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--no-config", "script.ts"],
  )
  .unwrap();
  assert!(r.get_bool("no-config"));
}

#[test]
fn levenshtein_basics() {
  // Verify the suggestion engine works
  let err = parse(
    &TEST_ROOT,
    &svec!["ende", "run", "--allow-raed", "script.ts"],
  )
  .unwrap_err();
  assert!(err.suggestion.as_ref().unwrap().contains("--allow-read"));
}

/// Every non-hidden option should carry a description in `--help`. The
/// cutover from clap silently dropped all of them once already; this keeps
/// the arg tables and the help renderer honest.
///
/// The permission args are not covered here: they are hidden from the
/// options table and documented in the "Permission options" section
/// instead, which `permission_help_section_is_rendered` covers.
#[test]
fn args_have_help_text() {
  const EXEMPT: &[&str] = &[
    // No help text on the clap side either.
    "branch",
    "builtin",
    "enable-testing-features",
    "eszip-internal-do-not-use",
    "external",
    "format",
    "help",
    "ext",
    "inspect-publish-uid",
    "json",
    "pr",
  ];

  fn walk(cmd: &CommandDef, path: &str, missing: &mut Vec<String>) {
    let args = cmd
      .args
      .iter()
      .chain(cmd.arg_groups.iter().copied().flatten());
    for arg in args {
      if arg.hidden || arg.positional || arg.help.is_empty() {
        if !arg.hidden && !arg.positional && !EXEMPT.contains(&arg.name) {
          missing.push(format!("{path} --{}", arg.name));
        }
        continue;
      }
    }
    for sub in cmd.subcommands {
      walk(sub, &format!("{path} {}", sub.name), missing);
    }
  }

  let mut missing = Vec::new();
  walk(&defs::ENDE_ROOT, "ende", &mut missing);
  missing.sort();
  missing.dedup();
  assert!(
    missing.is_empty(),
    "these options render with no description in --help:\n  {}",
    missing.join("\n  ")
  );
}

/// The permission flags are hidden from the options table, so the
/// "Permission options" section is the only place they are documented.
#[test]
fn permission_help_section_is_rendered() {
  let run = help::render_subcommand_help(&defs::ENDE_ROOT, "run").unwrap();
  assert!(run.contains("Permission options:"));
  assert!(run.contains("Allow file system read access"));
  assert!(run.contains("ENDE_TRACE_PERMISSIONS"));
  // Hidden from the table above, documented in the section below.
  assert!(!run.contains("  -R, --allow-read[=VALUE...]  \n"));

  // Commands without permission args don't get the section.
  let fmt = help::render_subcommand_help(&defs::ENDE_ROOT, "fmt").unwrap();
  assert!(!fmt.contains("Permission options:"));
}

/// `ENDE_ALLOW_*` only applies to compiled binaries, so only `ende compile`
/// and the root env var list document it.
#[test]
fn narrow_permissions_env_vars_are_documented() {
  let compile =
    help::render_subcommand_help(&defs::ENDE_ROOT, "compile").unwrap();
  assert!(compile.contains("ENDE_ALLOW_<KIND>"));
  let run = help::render_subcommand_help(&defs::ENDE_ROOT, "run").unwrap();
  assert!(!run.contains("ENDE_ALLOW_<KIND>"));
  let root = help::render_root_help(&defs::ENDE_ROOT);
  assert!(root.contains("ENDE_ALLOW_<KIND>"));
}

/// Commands that resolve a module graph but never run it take only the
/// import permissions — not the full permission set. These wrongly accepted
/// every permission flag during the clap cutover.
#[test]
fn graph_only_commands_take_only_import_permissions() {
  for cmd in ["cache", "check", "doc", "info", "transpile"] {
    let sub = defs::ENDE_ROOT.find_subcommand(cmd).unwrap();
    let names: Vec<&str> = sub
      .args
      .iter()
      .chain(sub.arg_groups.iter().copied().flatten())
      .map(|a| a.name)
      .collect();

    assert!(
      names.contains(&"allow-import") && names.contains(&"deny-import"),
      "`ende {cmd}` should accept the import permissions"
    );
    for denied in [
      "allow-all",
      "allow-read",
      "allow-write",
      "allow-net",
      "allow-env",
      "allow-run",
      "allow-sys",
      "allow-ffi",
      "no-prompt",
      "permission-set",
    ] {
      assert!(
        !names.contains(&denied),
        "`ende {cmd}` should not accept --{denied}"
      );
    }
  }
}

/// Flags that landed on `main` after this branch forked and were only wired
/// into the clap tables. The `--long` diff that caught the missing *flags*
/// can't see missing value choices, conflicts, or conversion wiring, so pin
/// them here.
#[test]
fn post_fork_flag_wiring() {
  // #36149: `ende fmt --ext` gained xml/svg.
  let fmt = defs::ENDE_ROOT.find_subcommand("fmt").unwrap();
  let ext = fmt.all_args().find(|a| a.name == "ext").unwrap();
  let ValueParser::Choices(choices) = ext.value_parser.as_ref().unwrap() else {
    panic!("fmt --ext should validate against a fixed list");
  };
  assert!(choices.contains(&"xml"));
  assert!(choices.contains(&"svg"));

  // #35748: `ende task --members` conflicts with --recursive and --filter.
  let task = defs::ENDE_ROOT.find_subcommand("task").unwrap();
  let members = task.all_args().find(|a| a.name == "members").unwrap();
  assert!(members.conflicts.contains(&"recursive"));
  assert!(members.conflicts.contains(&"filter"));
  let err =
    flags_from_vec(svec!["ende", "task", "--members", "--recursive", "dev"])
      .unwrap_err();
  assert!(
    err
      .to_string()
      .contains("the argument '--members' cannot be used with '--recursive'"),
    "got: {err}"
  );

  // #36099: --minimum-dependency-age reaches add/remove/info, not just the
  // runtime subcommands.
  for args in [
    svec!["ende", "add", "--min-dep-age=0", "jsr:@std/path"],
    svec!["ende", "remove", "--min-dep-age=0", "@std/path"],
    svec!["ende", "info", "--min-dep-age=0", "main.ts"],
  ] {
    let cmd = args[1].clone();
    let flags = flags_from_vec(args).unwrap();
    assert!(
      flags.minimum_dependency_age.is_some(),
      "`ende {cmd}` dropped --min-dep-age"
    );
  }
}

/// clap attached the unstable flags to every subcommand via its shared
/// `command()` builder, so a command that omits them rejects flags the old
/// parser accepted. Eight commands were missing them after the cutover.
#[test]
fn every_subcommand_accepts_unstable_flags() {
  fn accepts_unstable(cmd: &CommandDef) -> bool {
    cmd.all_args().any(|a| a.name == "unstable-cron")
      && cmd.all_args().any(|a| a.name == "unstable")
  }

  let mut missing = Vec::new();
  for sub in defs::ENDE_ROOT.subcommands {
    // `help` is the one command clap builds without them.
    if sub.name == "help" || sub.name.starts_with("json_reference") {
      continue;
    }
    if !accepts_unstable(sub) {
      missing.push(sub.name);
    }
  }
  assert!(
    missing.is_empty(),
    "these subcommands reject --unstable-* flags: {missing:?}"
  );

  // They stay hidden from `--help`, as they were under clap.
  let init = defs::ENDE_ROOT.find_subcommand("init").unwrap();
  assert!(
    init
      .all_args()
      .find(|a| a.name == "unstable")
      .unwrap()
      .hidden
  );
  // ...except on `vendor`, which documents the deprecation notice.
  let vendor = defs::ENDE_ROOT.find_subcommand("vendor").unwrap();
  assert!(
    !vendor
      .all_args()
      .find(|a| a.name == "unstable")
      .unwrap()
      .hidden
  );
}

// (Ende only.) `--json` and `--plain` where scripts read the output, and
// publish's token sources.
#[test]
fn output_formats_and_token_file() {
  use crate::flags::*;
  let output_of =
    |args: Vec<String>| match flags_from_vec(args).unwrap().subcommand {
      EndeSubcommand::List(f) => f.output,
      EndeSubcommand::Why(f) => f.output,
      EndeSubcommand::Outdated(f) => f.output,
      EndeSubcommand::Task(f) => f.output,
      other => panic!("unexpected {other:?}"),
    };
  assert_eq!(
    output_of(svec!["ende", "list", "--json"]),
    OutputFormat::Json
  );
  assert_eq!(
    output_of(svec!["ende", "list", "--plain"]),
    OutputFormat::Plain
  );
  assert_eq!(output_of(svec!["ende", "list"]), OutputFormat::Human);
  assert_eq!(
    output_of(svec!["ende", "why", "--json", "@std/path"]),
    OutputFormat::Json
  );
  assert_eq!(
    output_of(svec!["ende", "outdated", "--plain"]),
    OutputFormat::Plain
  );
  assert_eq!(
    output_of(svec!["ende", "task", "--json"]),
    OutputFormat::Json
  );
  // after the task name, it's the task's own argument
  let flags = flags_from_vec(svec!["ende", "task", "build", "--json"]).unwrap();
  assert_eq!(flags.argv, svec!["--json"]);
  assert!(flags_from_vec(svec!["ende", "task", "--json", "build"]).is_err());
  assert!(
    flags_from_vec(svec!["ende", "outdated", "--json", "--update"]).is_err()
  );
  assert!(flags_from_vec(svec!["ende", "list", "--json", "--plain"]).is_err());

  let EndeSubcommand::Check(check) =
    flags_from_vec(svec!["ende", "check", "--json"])
      .unwrap()
      .subcommand
  else {
    panic!()
  };
  assert!(check.json);
  let EndeSubcommand::Test(test) =
    flags_from_vec(svec!["ende", "test", "--json"])
      .unwrap()
      .subcommand
  else {
    panic!()
  };
  assert_eq!(test.reporter, TestReporterConfig::Json);

  let EndeSubcommand::Publish(publish) =
    flags_from_vec(svec!["ende", "publish", "--token-file", "t.txt"])
      .unwrap()
      .subcommand
  else {
    panic!()
  };
  assert_eq!(publish.token_file.as_deref(), Some("t.txt"));
  assert!(
    flags_from_vec(svec![
      "ende",
      "publish",
      "--token",
      "-",
      "--token-file",
      "t"
    ])
    .is_err()
  );
}

// A permission or prompt flag given `=false` is an error, not a grant.
#[test]
fn ende_flags_that_take_no_value_reject_an_inline_value() {
  use crate::flags::*;
  for (args, message) in [
    (
      svec!["ende", "run", "--allow-all=false", "main.ts"],
      "unexpected value 'false' for '--allow-all' found; no more were expected",
    ),
    (
      svec!["ende", "run", "--allow-all=true", "main.ts"],
      "unexpected value 'true' for '--allow-all' found; no more were expected",
    ),
    (
      svec!["ende", "run", "--no-prompt=false", "main.ts"],
      "unexpected value 'false' for '--no-prompt' found; no more were expected",
    ),
    (
      svec!["ende", "run", "--quiet=false", "main.ts"],
      "unexpected value 'false' for '--quiet' found; no more were expected",
    ),
    (
      svec!["ende", "--quiet=false", "run", "main.ts"],
      "unexpected value 'false' for '--quiet' found; no more were expected",
    ),
    (
      svec!["ende", "run", "-A=false", "main.ts"],
      "unexpected argument '-=' found",
    ),
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.message, message, "{args:?}");
  }
  // A flag with an optional value still takes one.
  let flags = flags_from_vec(svec!["ende", "run", "--help=full"]).unwrap();
  assert!(matches!(flags.subcommand, EndeSubcommand::Help(_)));
  let flags =
    flags_from_vec(svec!["ende", "run", "--frozen=false", "main.ts"]).unwrap();
  assert_eq!(flags.frozen_lockfile, Some(false));
}

#[test]
fn an_invalid_min_dep_age_is_an_error() {
  use crate::flags::*;
  for flag in ["--min-dep-age=2days", "--minimum-dependency-age=2days"] {
    let err =
      flags_from_vec(svec!["ende", "run", flag, "main.ts"]).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::InvalidValue);
    assert_eq!(
      err.message,
      "invalid value '2days' for '--min-dep-age': expected minutes, RFC3339 datetime, or ISO-8601 duration"
    );
  }
  let flags =
    flags_from_vec(svec!["ende", "add", "--min-dep-age=P2D", "jsr:@std/path"])
      .unwrap();
  assert!(matches!(
    flags.minimum_dependency_age,
    Some(NewestDependencyDate::Enabled(_))
  ));
}

#[test]
fn upgrade_pr_flag_takes_a_number() {
  use crate::flags::*;
  for (pr, expected) in [("123", 123), ("#123", 123)] {
    let flags = flags_from_vec(svec!["ende", "upgrade", "--pr", pr]).unwrap();
    let EndeSubcommand::Upgrade(upgrade) = flags.subcommand else {
      panic!()
    };
    assert_eq!(upgrade.pr, Some(expected));
  }
  for pr in ["abc", "#x", "-1", "+5", "0", "#0", "##1"] {
    let err = flags_from_vec(svec!["ende", "upgrade", format!("--pr={pr}")])
      .unwrap_err();
    assert_eq!(err.kind, CliErrorKind::InvalidValue);
    assert_eq!(err.message, format!("invalid PR number: '{pr}'"));
  }
  // `ende upgrade pr <number>` takes the same numbers.
  let err = flags_from_vec(svec!["ende", "upgrade", "pr", "+5"]).unwrap_err();
  assert_eq!(err.message, "invalid PR number: '+5'");
}

#[test]
fn an_invalid_renderer_inspector_address_is_an_error() {
  use crate::flags::*;
  let err = flags_from_vec(svec![
    "ende",
    "desktop",
    "--inspect-renderer=127.0.0.1:99999",
    "main.ts"
  ])
  .unwrap_err();
  assert_eq!(err.kind, CliErrorKind::InvalidValue);
  assert_eq!(err.message, "Invalid inspector port '99999'");
  let flags = flags_from_vec(svec![
    "ende",
    "desktop",
    "--inspect-renderer=127.0.0.1:9333",
    "main.ts"
  ])
  .unwrap();
  let EndeSubcommand::Desktop(desktop) = flags.subcommand else {
    panic!()
  };
  assert_eq!(
    desktop.inspect_renderer,
    Some("127.0.0.1:9333".parse().unwrap())
  );
}

#[test]
fn task_frozen_takes_a_bool() {
  let err =
    flags_from_vec(svec!["ende", "task", "--frozen=yes", "build"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::InvalidValue);
  let flags =
    flags_from_vec(svec!["ende", "task", "--frozen=false", "build"]).unwrap();
  assert_eq!(flags.frozen_lockfile, Some(false));
}

// (Ende only.) clap took any `--check=<value>` and `--no-check=<value>` and
// ignored the ones it didn't know, so `--check=true` checked nothing.
#[test]
fn check_and_vendor_values_are_validated_everywhere() {
  use crate::flags::*;
  for sub in defs::ENDE_ROOT.subcommands {
    for arg in sub.all_args() {
      let expected = match arg.name {
        "check" if arg.action != ArgAction::SetTrue => {
          ValueParser::Choices(&["all"])
        }
        "no-check" => ValueParser::Choices(&["remote"]),
        "vendor" => ValueParser::Bool,
        _ => continue,
      };
      assert_eq!(
        arg.value_parser,
        Some(expected),
        "`ende {} --{}`",
        sub.name,
        arg.name
      );
    }
  }

  for (args, message) in [
    (
      svec!["ende", "run", "--check=true", "main.ts"],
      "invalid value 'true' for '--check': possible values: all",
    ),
    (
      svec!["ende", "test", "--check=remote"],
      "invalid value 'remote' for '--check': possible values: all",
    ),
    (
      svec!["ende", "run", "--no-check=all", "main.ts"],
      "invalid value 'all' for '--no-check': possible values: remote",
    ),
    (
      svec!["ende", "clean", "--vendor=maybe"],
      "invalid value 'maybe' for '--vendor'",
    ),
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::InvalidValue, "{args:?}");
    assert_eq!(err.message, message, "{args:?}");
  }

  let flags =
    flags_from_vec(svec!["ende", "run", "--check=all", "main.ts"]).unwrap();
  assert_eq!(flags.type_check_mode, TypeCheckMode::All);
  let flags =
    flags_from_vec(svec!["ende", "run", "--no-check=remote", "main.ts"])
      .unwrap();
  assert_eq!(flags.type_check_mode, TypeCheckMode::Local);
  let flags = flags_from_vec(svec![
    "ende",
    "clean",
    "--except",
    "--vendor=false",
    "main.ts"
  ])
  .unwrap();
  assert_eq!(flags.vendor, Some(false));
}

// After the script, `--allow-all=false` is the script's own argument.
#[test]
fn flags_after_the_script_go_to_the_script() {
  for args in [
    svec!["ende", "run", "main.ts", "--allow-all=false"],
    svec!["ende", "run", "main.ts", "--", "--allow-all=false"],
    svec!["ende", "main.ts", "--allow-all=false"],
  ] {
    let flags = flags_from_vec(args.clone()).unwrap();
    assert!(!flags.permissions.allow_all, "{args:?}");
    assert_eq!(
      flags.argv.last().map(String::as_str),
      Some("--allow-all=false"),
      "{args:?}"
    );
  }
}
