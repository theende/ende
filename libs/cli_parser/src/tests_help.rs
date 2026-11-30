// Copyright 2018-2026 the Deno authors. MIT license.
#![allow(
  clippy::useless_vec,
  reason = "svec! macro creates Vec<String> for test inputs"
)]
//! (Ende only.) Help that teaches, and flags that mean one thing.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use crate::CliErrorKind;
use crate::convert::flags_from_vec;
use crate::defs::ENDE_ROOT;
use crate::flags::*;
use crate::help::HelpContext;
use crate::help::render_help_for;
use crate::types::CommandDef;

macro_rules! svec {
  ($($x:expr),* $(,)?) => {
    vec![$($x.to_string()),*]
  };
}

/// Commands left out of the top-level list.
const HIDDEN: &[&str] = &["vendor", "json_reference"];

fn command(name: &str) -> &'static CommandDef {
  ENDE_ROOT.find_subcommand(name).unwrap()
}

fn help_at_80(cmd: &CommandDef) -> String {
  render_help_for(cmd, HelpContext::Default, 80)
}

fn help_from(args: Vec<String>) -> String {
  match flags_from_vec(args.clone()).unwrap().subcommand {
    EndeSubcommand::Help(help) => help.help,
    other => panic!("{args:?} did not show help: {other:?}"),
  }
}

fn visible_commands() -> impl Iterator<Item = &'static CommandDef> {
  ENDE_ROOT
    .subcommands
    .iter()
    .filter(|cmd| !HIDDEN.contains(&cmd.name))
}

// ---- examples and links ----

#[test]
fn every_command_has_one_to_three_examples() {
  for cmd in visible_commands().chain(std::iter::once(&ENDE_ROOT)) {
    let count = cmd.examples.len();
    assert!((1..=3).contains(&count), "{}: {count} examples", cmd.name);
    for example in cmd.examples {
      assert!(example.command.contains("ende "), "{}", example.command);
      assert!(!example.about.is_empty(), "{}", example.command);
    }
  }
}

#[test]
fn the_examples_come_first() {
  let help = help_at_80(command("add"));
  assert!(
    help.starts_with("Add dependencies\n\nExamples:\n  "),
    "{help}"
  );
  let examples = help.find("Examples:").unwrap();
  let usage = help.find("Usage:").unwrap();
  assert!(examples < usage, "{help}");
  assert!(help.contains("    ende add jsr:@ende/path\n"), "{help}");
}

#[test]
fn the_top_level_help_ends_with_docs_and_bugs() {
  let help = help_at_80(&ENDE_ROOT);
  assert!(
    help.ends_with(
      "\nDocs: https://docs.ende.sh\nBugs: https://github.com/theende/ende/issues\n"
    ),
    "{help}"
  );
}

#[test]
fn a_command_help_ends_with_its_docs_link() {
  let help = help_at_80(command("test"));
  assert!(
    help.ends_with("\nDocs: https://docs.ende.sh/go/test\n"),
    "{help}"
  );
}

#[test]
fn the_top_level_help_groups_every_command_once() {
  let help = help_at_80(&ENDE_ROOT);
  let commands = &help
    [help.find("\nCommands:\n").unwrap()..help.find("\nOptions:\n").unwrap()];
  for heading in ["Execution:", "Dependency management:", "Tooling:"] {
    assert!(commands.contains(&format!("\n  {heading}\n")), "{commands}");
  }
  for cmd in visible_commands() {
    let listed = commands
      .lines()
      .filter(|line| line.starts_with(&format!("    {} ", cmd.name)))
      .count();
    assert_eq!(listed, 1, "{} in\n{commands}", cmd.name);
  }
  for hidden in HIDDEN {
    assert!(!commands.contains(&format!("    {hidden} ")), "{commands}");
  }
}

// ---- usage lines ----

#[test]
fn usage_lines_bracket_what_is_optional() {
  for (name, usage) in [
    ("add", "Usage: ende add [OPTIONS] <PACKAGES>...\n"),
    ("upgrade", "Usage: ende upgrade [OPTIONS] [VERSION]\n"),
    ("eval", "Usage: ende eval [OPTIONS] <CODE> [ARGS]...\n"),
    ("run", "Usage: ende run [OPTIONS] <SCRIPT> [ARGS]...\n"),
    ("watch", "Usage: ende watch [OPTIONS] <SCRIPT> [ARGS]...\n"),
    ("serve", "Usage: ende serve [OPTIONS] <SCRIPT> [ARGS]...\n"),
    (
      "compile",
      "Usage: ende compile [OPTIONS] <SCRIPT> [ARGS]...\n",
    ),
    (
      "desktop",
      "Usage: ende desktop [OPTIONS] <SCRIPT> [ARGS]...\n",
    ),
    ("x", "Usage: ende x [OPTIONS] <PACKAGE> [ARGS]...\n"),
    (
      "init",
      "Usage: ende init [OPTIONS] [DIR]\n       ende init [OPTIONS] --jsr <PACKAGE> [ARGS]...\n",
    ),
    ("completions", "Usage: ende completions [OPTIONS] [SHELL]\n"),
    (
      "test",
      "Usage: ende test [OPTIONS] [FILES]... [-- [ARGS]...]\n",
    ),
  ] {
    let help = help_at_80(command(name));
    assert!(help.contains(usage), "{name}:\n{help}");
  }
  let help = help_at_80(&ENDE_ROOT);
  assert!(
    help.contains(
      "Usage: ende [OPTIONS] [COMMAND]\n       ende [OPTIONS] [SCRIPT] [ARGS]...\n"
    ),
    "{help}"
  );
}

// ---- missing arguments ----

#[test]
fn a_missing_argument_is_named_with_usage_and_an_example() {
  let err = flags_from_vec(svec!["ende", "add"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::MissingRequired);
  assert_eq!(
    err.to_string(),
    "error: ende add needs <PACKAGES>.\n  Usage: ende add [OPTIONS] <PACKAGES>...\n  Example: ende add jsr:@ende/path\n  See `ende add --help` for the options."
  );
  let err = flags_from_vec(svec!["ende", "eval"]).unwrap_err();
  assert_eq!(
    err.to_string(),
    "error: ende eval needs code to run.\n  Usage: ende eval [OPTIONS] <CODE> [ARGS]...\n  Example: ende eval \"console.log(1 + 2)\"\n  See `ende eval --help` for the options."
  );
  // `ende watch` names itself, not `ende run`.
  let err = flags_from_vec(svec!["ende", "watch"]).unwrap_err();
  assert!(
    err.to_string().starts_with(
      "error: ende watch needs a script to run.\n  Usage: ende watch [OPTIONS] <SCRIPT> [ARGS]...\n"
    ),
    "{err}"
  );
  assert!(err.to_string().contains("See `ende watch --help`"), "{err}");
  let err = flags_from_vec(svec!["ende", "serve"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::MissingRequired);
  assert!(
    err
      .to_string()
      .starts_with("error: ende serve needs a script to serve."),
    "{err}"
  );
  let err = flags_from_vec(svec!["ende", "x"]).unwrap_err();
  assert!(
    err
      .to_string()
      .starts_with("error: ende x needs a JSR package or a URL to run."),
    "{err}"
  );
  // ...unless what it would need is replaced by a flag that excludes it.
  assert!(flags_from_vec(svec!["ende", "x", "--install-alias"]).is_ok());
}

/// The commands whose argument the command itself requires (the parser
/// doesn't): `ende run` lists the tasks first, and compile and desktop tell
/// a folder from a file.
const REQUIRED_BY_THE_COMMAND: &[&str] = &["run", "compile", "desktop"];

// Each usage line says what's required as the parser and the command do.
#[test]
fn usage_lines_agree_with_the_parser() {
  for cmd in visible_commands() {
    let usage = crate::help::usage(cmd);
    let first = usage.lines().next().unwrap();
    let shows_required = first.contains('<');
    let parser_requires = flags_from_vec(svec!["ende", cmd.name])
      .is_err_and(|err| err.kind == CliErrorKind::MissingRequired);
    assert_eq!(
      shows_required,
      parser_requires || REQUIRED_BY_THE_COMMAND.contains(&cmd.name),
      "{}: {usage}",
      cmd.name
    );
  }
}

// Argument names are words a user knows, not internal ids.
#[test]
fn argument_names_are_plain_words() {
  for cmd in visible_commands().chain(std::iter::once(&ENDE_ROOT)) {
    let usage = if cmd.name == "ende" {
      let help = help_at_80(cmd);
      help
        .lines()
        .skip_while(|l| !l.starts_with("Usage:"))
        .take(2)
        .collect::<Vec<_>>()
        .join("\n")
    } else {
      crate::help::usage(cmd)
    };
    for word in usage.split(|c: char| c.is_whitespace() || c == '.') {
      let name = word.trim_matches(|c| "<>[]".contains(c));
      if word.starts_with(['<', '[']) && !name.starts_with('-') {
        assert!(
          name.chars().all(|c| c.is_ascii_uppercase()),
          "{}: {word} in {usage}",
          cmd.name
        );
      }
    }
  }
}

#[test]
fn init_parses_its_own_flags_after_the_folder() {
  help_from(svec!["ende", "init", "foo", "-h"]);
  let err =
    flags_from_vec(svec!["ende", "init", "foo", "--bogus"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
  let flags =
    flags_from_vec(svec!["ende", "init", "foo", "--lib", "-y"]).unwrap();
  match flags.subcommand {
    EndeSubcommand::Init(init) => {
      assert_eq!(init.dir.as_deref(), Some("foo"));
      assert!(init.lib && init.yes);
    }
    other => panic!("{other:?}"),
  }
  // With --jsr, what follows the package is the initializer's.
  let flags =
    flags_from_vec(svec!["ende", "init", "--jsr", "@a/b", "x", "--y", "-h"])
      .unwrap();
  match flags.subcommand {
    EndeSubcommand::Init(init) => {
      assert_eq!(init.package.as_deref(), Some("jsr:@a/b"));
      assert_eq!(init.package_args, svec!["x", "--y", "-h"]);
    }
    other => panic!("{other:?}"),
  }
}

// ---- --help contexts ----

#[test]
fn help_unstable_adds_the_unstable_flags() {
  let default = help_at_80(command("run"));
  assert!(!default.contains("--unstable-cron"), "{default}");
  let unstable = render_help_for(command("run"), HelpContext::Unstable, 80);
  assert!(unstable.contains("\nUnstable options:\n"), "{unstable}");
  assert!(unstable.contains("--unstable-cron"), "{unstable}");
  assert!(!unstable.contains("--trace-ops"), "{unstable}");
  assert_eq!(
    help_from(svec!["ende", "run", "--help=unstable"]),
    unstable_at_detected_width("run")
  );
}

fn unstable_at_detected_width(name: &str) -> String {
  render_help_for(
    command(name),
    HelpContext::Unstable,
    crate::help::help_width(),
  )
}

#[test]
fn help_full_shows_every_flag() {
  let full = render_help_for(command("test"), HelpContext::Full, 80);
  assert!(full.contains("--trace-leaks"), "{full}");
  // but not the internal ones
  let full = render_help_for(command("run"), HelpContext::Full, 80);
  assert!(!full.contains("do-not-use"), "{full}");
  assert!(full.contains("--unstable-cron"), "{full}");
  // The permission flags have their own section, in every context.
  assert_eq!(
    full.matches("--allow-read[=<PATH>...]").count(),
    1,
    "{full}"
  );
}

#[test]
fn an_empty_help_context_is_the_default() {
  assert_eq!(
    help_from(svec!["ende", "fmt", "--help="]),
    help_from(svec!["ende", "fmt", "--help"])
  );
}

#[test]
fn an_unknown_help_context_is_an_error() {
  for args in [
    svec!["ende", "--help=bogus"],
    svec!["ende", "fmt", "--help=bogus"],
  ] {
    let err = flags_from_vec(args).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::InvalidValue);
    assert_eq!(
      err.to_string(),
      "error: invalid value 'bogus' for '--help': possible values: unstable, full"
    );
  }
}

#[test]
fn the_help_flag_says_what_it_does() {
  let help = ENDE_ROOT.find_arg_long("help").unwrap().help;
  assert!(help.contains("--help=unstable"), "{help}");
  assert!(help.contains("--help=full"), "{help}");
}

// ---- -h wins ----

#[test]
fn help_wins_over_a_bad_flag_or_value() {
  for args in [
    svec!["ende", "run", "-h", "--bogus"],
    svec!["ende", "run", "--bogus", "-h"],
    svec!["ende", "completions", "bogus", "-h"],
    svec!["ende", "completions", "bash", "extra", "--help"],
    svec!["ende", "test", "--reporter=zzz", "-h"],
    svec!["ende", "-h", "--bogus"],
  ] {
    help_from(args);
  }
}

#[test]
fn a_script_keeps_its_own_help_flag() {
  let flags =
    flags_from_vec(svec!["ende", "run", "main.ts", "--bogus", "-h"]).unwrap();
  assert_eq!(flags.argv, svec!["--bogus", "-h"]);
}

#[test]
fn bad_flags_are_still_errors_without_help() {
  let err =
    flags_from_vec(svec!["ende", "run", "--bogus", "main.ts"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
  let err = flags_from_vec(svec!["ende", "completions", "bogus"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::InvalidValue);
  // Only help wins, not --version.
  let err = flags_from_vec(svec!["ende", "--version", "--bogus"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
}

// ---- short flags ----

/// Every short letter, and the long flags it reaches, across all commands.
fn short_flag_meanings() -> BTreeMap<char, BTreeSet<&'static str>> {
  let mut meanings: BTreeMap<char, BTreeSet<&'static str>> = BTreeMap::new();
  for cmd in ENDE_ROOT
    .subcommands
    .iter()
    .chain(std::iter::once(&ENDE_ROOT))
  {
    for arg in cmd.all_args() {
      if let Some(short) = cmd.visible_short(arg) {
        meanings.entry(short).or_default().insert(arg.long.unwrap());
      }
    }
  }
  meanings
}

#[test]
fn each_short_flag_means_one_thing() {
  for (short, longs) in short_flag_meanings() {
    // `-r` is --reload where a command doesn't recurse, and --recursive
    // on the workspace commands (task, list, outdated, update).
    if short == 'r' {
      assert_eq!(longs, BTreeSet::from(["recursive", "reload"]));
      continue;
    }
    assert_eq!(longs.len(), 1, "-{short}: {longs:?}");
  }
}

#[test]
fn n_is_dry_run() {
  assert_eq!(
    short_flag_meanings().get(&'n'),
    Some(&BTreeSet::from(["dry-run"]))
  );
  for args in [
    svec!["ende", "upgrade", "-n"],
    svec!["ende", "publish", "-n"],
    svec!["ende", "clean", "-n"],
    svec!["ende", "bump-version", "-n", "patch"],
  ] {
    let parsed = crate::parse(&ENDE_ROOT, &args).unwrap();
    assert!(parsed.get_bool("dry-run"), "{args:?}");
  }
}

#[test]
fn reload_has_no_short_flag_where_r_is_recursive() {
  for name in ["outdated", "update"] {
    let help = help_at_80(command(name));
    assert!(help.contains("  -r, --recursive"), "{help}");
    assert!(help.contains("      --reload"), "{help}");
    assert!(!help.contains("-r, --reload"), "{help}");
  }
  let help = help_at_80(command("run"));
  assert!(help.contains("  -r, --reload"), "{help}");
}

#[test]
fn a_moved_short_flag_still_works_and_is_reported() {
  for (args, name, value, short, long) in [
    (
      svec!["ende", "task", "-f", "@x/a", "build"],
      "filter",
      Some("@x/a"),
      'f',
      "filter",
    ),
    (
      svec!["ende", "install", "-g", "-n", "serve", "x.ts"],
      "name",
      Some("serve"),
      'n',
      "name",
    ),
    (
      svec!["ende", "x", "-p", "jsr:@a/b", "c"],
      "package",
      Some("jsr:@a/b"),
      'p',
      "package",
    ),
    (
      svec!["ende", "clean", "-e", "main.ts"],
      "except",
      None,
      'e',
      "except",
    ),
    (
      svec!["ende", "outdated", "-u"],
      "update",
      None,
      'u',
      "update",
    ),
  ] {
    let parsed = crate::parse(&ENDE_ROOT, &args).unwrap();
    assert!(parsed.contains(name), "{args:?}");
    assert_eq!(parsed.get_one(name), value, "{args:?}");
    assert_eq!(parsed.deprecated_shorts, vec![(short, long)], "{args:?}");
    // Once per letter, however often it's typed.
    let mut twice = args.clone();
    twice.insert(2, format!("-{short}"));
    if short == 'u' {
      let parsed = crate::parse(&ENDE_ROOT, &twice).unwrap();
      assert_eq!(parsed.deprecated_shorts, vec![(short, long)], "{twice:?}");
    }
    // and the help doesn't show it
    let help = help_at_80(command(&args[1]));
    assert!(!help.contains(&format!("-{short}, --{long}")), "{help}");
  }
  // The long flags report nothing.
  let parsed =
    crate::parse(&ENDE_ROOT, &svec!["ende", "task", "--filter", "a", "b"])
      .unwrap();
  assert!(parsed.deprecated_shorts.is_empty());
}

// ---- help text ----

#[test]
fn command_help_shows_the_global_flags() {
  let help = help_at_80(command("add"));
  let global = &help[help.find("\nGlobal options:\n").expect(&help)..];
  assert!(global.contains("  -h, --help[=<CONTEXT>]"), "{global}");
  assert!(global.contains("  -q, --quiet"), "{global}");
  assert!(global.contains("  -L, --log-level <LEVEL>"), "{global}");
  // every global flag, from the list rather than by hand
  for long in ["--no-color", "--http-timeout", "--version"] {
    assert!(global.contains(long), "{long} in {global}");
  }
  for arg in crate::defs::GLOBAL_ARGS.iter().filter(|a| !a.hidden) {
    let long = format!("--{}", arg.long.unwrap());
    assert!(help.contains(&long), "{long} in {help}");
  }
}

#[test]
fn flags_that_had_no_help_have_it() {
  for (name, long) in
    [("repl", "json"), ("upgrade", "pr"), ("upgrade", "branch")]
  {
    let arg = command(name).find_arg_long(long).unwrap();
    assert!(!arg.help.is_empty(), "{name} --{long}");
  }
}

#[test]
fn choices_are_listed_in_the_help() {
  // Wide enough not to wrap.
  let help = render_help_for(command("test"), HelpContext::Default, 200);
  assert!(
    help.contains("[possible values: pretty, dot, junit, tap, json]"),
    "{help}"
  );
}

#[test]
fn a_typo_suggests_the_closest_command_first() {
  let err = flags_from_vec(svec!["ende", "instal"]).unwrap_err();
  assert!(
    err
      .to_string()
      .contains("tip: some similar commands exist: 'install', 'uninstall'"),
    "{err}"
  );
}

#[test]
fn test_from_stdin_is_a_usage_error() {
  let err = flags_from_vec(svec!["ende", "test", "-"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::InvalidValue);
  assert!(err.to_string().contains("stdin"), "{err}");
}

// ---- wrapping ----

#[test]
fn help_wraps_to_the_width() {
  for width in [80, 60] {
    for cmd in ENDE_ROOT
      .subcommands
      .iter()
      .chain(std::iter::once(&ENDE_ROOT))
    {
      let help = render_help_for(cmd, HelpContext::Full, width);
      for line in help.lines() {
        if line.chars().count() > width {
          // Only a word too long to break may stick out.
          assert!(
            line
              .split_whitespace()
              .any(|w| w.chars().count() > width / 3),
            "{} at {width}: {line}",
            cmd.name
          );
        }
      }
    }
  }
}

#[test]
fn a_wrapped_line_hangs_under_its_description() {
  assert_eq!(
    crate::help::wrap_line("  --foo  aaa bbb ccc ddd eee fff", 30),
    "  --foo  aaa bbb ccc ddd eee\n         fff"
  );
  assert_eq!(
    crate::help::wrap_line("    continued text here and more", 30),
    "    continued text here and\n    more"
  );
  // Two spaces inside a description aren't a new column.
  assert_eq!(
    crate::help::wrap_line("          --a  |  --a=b cccccccccc dddd", 30),
    "          --a  |  --a=b\n          cccccccccc dddd"
  );
  assert_eq!(crate::help::wrap_line("short", 30), "short");
}

// ---- examples, again ----

#[test]
fn examples_that_download_say_so() {
  for name in ["compile", "desktop"] {
    for example in command(name).examples {
      assert!(example.about.contains("(network"), "{}", example.about);
    }
  }
  // Without --hmr, `ende desktop` packages the app; it doesn't run it.
  for example in command("desktop").examples {
    assert!(
      !example.about.contains("run a desktop app"),
      "{}",
      example.about
    );
  }
}

// ---- completions ----

#[test]
fn completions_leave_out_removed_and_internal_commands() {
  for shell in ["bash", "zsh", "fish", "powershell"] {
    let text =
      String::from_utf8(crate::completions::generate(shell, &ENDE_ROOT))
        .unwrap();
    // (`--vendor` is a flag, and stays.)
    for line in text
      .lines()
      .filter(|l| !l.contains("-vendor") && !l.contains("vendor folder"))
    {
      assert!(!line.contains("vendor"), "{shell}: {line}");
    }
    assert!(!text.contains("json_reference"), "{shell}");
  }
}

// ---- wrapping, again ----

#[test]
fn a_narrow_terminal_moves_wide_tables_under_their_labels() {
  let help = render_help_for(command("run"), HelpContext::Default, 60);
  let permissions = &help[help.find("Permission options:").unwrap()..];
  for line in permissions.lines() {
    let leading = line.len() - line.trim_start().len();
    assert!(leading < 20, "{line}\n{permissions}");
  }
  assert!(
    permissions.contains("\n  -A, --allow-all\n      Allow all permissions.\n"),
    "{permissions}"
  );
}

#[test]
fn a_word_too_long_for_any_line_stays_on_the_current_one() {
  assert_eq!(
    crate::help::wrap_line("    (e.g. aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)", 20),
    "    (e.g. aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)"
  );
}
