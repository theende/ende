// Copyright 2018-2026 the Deno authors. MIT license.
//! Help text rendering for the Ende CLI parser.
//!
//! Walks a `CommandDef` and its `ArgDef` list to produce formatted help text.

use crate::error::CliError;
use crate::types::*;

/// (Ende only.) What `--help=<CONTEXT>` asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpContext {
  /// `--help`: the flags most people need.
  Default,
  /// `--help=unstable`: also the `--unstable-*` flags.
  Unstable,
  /// `--help=full`: every flag.
  Full,
}

impl HelpContext {
  /// The context from the values given to `--help` (the last one wins).
  /// Anything but `unstable` or `full` is a usage error.
  /// (Ende only.) An empty value (`--help=`) is the default help.
  pub fn from_values(values: &[String]) -> Result<Self, CliError> {
    let values = values.iter().filter(|v| !v.is_empty()).collect::<Vec<_>>();
    for value in &values {
      ValueParser::Choices(&["unstable", "full"]).validate(value, "--help")?;
    }
    Ok(match values.last().map(|v| v.as_str()) {
      Some("unstable") => HelpContext::Unstable,
      Some("full") => HelpContext::Full,
      _ => HelpContext::Default,
    })
  }
}

/// Render help text for a command, wrapped to the terminal.
pub fn render_help(cmd: &CommandDef) -> String {
  render_help_for(cmd, HelpContext::Default, help_width())
}

/// (Ende only.) The width help wraps to: the terminal's (stdout's, else
/// stderr's), up to 100 columns so lines stay readable, or 80 when stdout
/// isn't a terminal (so piped help, and the spec snapshots, are always the
/// same).
pub fn help_width() -> usize {
  use std::io::IsTerminal;
  if !std::io::stdout().is_terminal() {
    return 80;
  }
  stdout_size()
    .or_else(|_| ende_runtime::ops::tty::console_size_of_stderr())
    .map(|size| (size.cols as usize).clamp(40, 100))
    .unwrap_or(80)
}

/// The size of the terminal stdout is on, through a duplicate of its handle
/// (closing the duplicate leaves stdout open).
fn stdout_size() -> std::io::Result<ende_runtime::ops::tty::ConsoleSize> {
  #[cfg(unix)]
  let owned = {
    use std::os::fd::AsFd;
    std::io::stdout().as_fd().try_clone_to_owned()?
  };
  #[cfg(windows)]
  let owned = {
    use std::os::windows::io::AsHandle;
    std::io::stdout().as_handle().try_clone_to_owned()?
  };
  ende_runtime::ops::tty::console_size(&std::fs::File::from(owned))
}

/// (Ende only.) Render help for `context`, wrapped to `width` columns.
pub fn render_help_for(
  cmd: &CommandDef,
  context: HelpContext,
  width: usize,
) -> String {
  let mut out = String::new();
  // A table whose description column leaves too little room at this width
  // (the permission flags, on a narrow terminal) gets each description
  // under its label instead, with the row's continuation lines: (the old
  // column, the new one).
  let mut moved: Option<(usize, usize)> = None;
  for line in render_unwrapped(cmd, context).lines() {
    let leading = leading_spaces(line);
    if let Some((column, indent)) = moved {
      if leading >= column && !line.trim().is_empty() {
        let line = format!(
          "{}{}",
          " ".repeat(indent + leading - column),
          &line[leading..]
        );
        out.push_str(&wrap_line(&line, width));
        out.push('\n');
        continue;
      }
      moved = None;
    }
    if let Some(column) = table_column(line)
      && column + 20 > width
    {
      let indent = leading + 4;
      out.push_str(line[..column].trim_end());
      out.push('\n');
      let description = format!("{}{}", " ".repeat(indent), &line[column..]);
      out.push_str(&wrap_line(&description, width));
      out.push('\n');
      moved = Some((column, indent));
      continue;
    }
    out.push_str(&wrap_line(line, width));
    out.push('\n');
  }
  out
}

fn render_unwrapped(cmd: &CommandDef, context: HelpContext) -> String {
  let mut out = String::new();
  let is_root = cmd.name == "ende";

  // Header
  if !cmd.about.is_empty() {
    out.push_str(cmd.about);
    out.push_str("\n\n");
  }

  // (Ende only.) Examples first, as clap's old top-level help had them.
  if !cmd.examples.is_empty() {
    out.push_str("Examples:\n");
    for example in cmd.examples {
      out.push_str(&format!("  {}:\n    {}\n", example.about, example.command));
    }
    out.push('\n');
  }

  // Usage line
  if is_root {
    out.push_str(
      "Usage: ende [OPTIONS] [COMMAND]\n       ende [OPTIONS] [SCRIPT] [ARGS]...\n",
    );
  } else {
    out.push_str(&format!("Usage: {}\n", usage(cmd)));
  }

  // Subcommands section
  if !cmd.subcommands.is_empty() {
    out.push_str("\nCommands:\n");
    out.push_str(&render_command_groups(cmd));
  }

  // Options section. The permission args are documented in their own
  // section below, in every context.
  let flags = unique_args(cmd.all_args().filter(|a| {
    !a.positional
      && !is_permission_arg(a)
      && match context {
        HelpContext::Default | HelpContext::Unstable => !a.hidden,
        // (Ende only.) Internal flags stay out even here: they have no
        // help text, or say "do not use" in their name.
        HelpContext::Full => {
          !a.hidden || (!is_unstable_arg(a) && !is_internal_arg(a))
        }
      }
  }));
  if !flags.is_empty() {
    out.push_str("\nOptions:\n");
    for arg in flags {
      out.push_str(&render_flag(cmd.visible_short(arg), arg));
    }
  }

  // (Ende only.) The hidden `--unstable-*` flags, for --help=unstable.
  if context != HelpContext::Default {
    let unstable = unique_args(
      cmd
        .all_args()
        .filter(|a| a.hidden && is_unstable_arg(a) && a.name != "unstable"),
    );
    if !unstable.is_empty() {
      out.push_str("\nUnstable options:\n");
      for arg in unstable {
        out.push_str(&render_flag(cmd.visible_short(arg), arg));
      }
    }
  }

  // (Ende only.) The global flags, which every command accepts, unless the
  // command lists its own copy.
  if !is_root {
    let globals = crate::defs::GLOBAL_ARGS
      .iter()
      .filter(|a| !a.hidden && !a.positional)
      .filter(|a| a.long.is_none_or(|long| cmd.find_arg_long(long).is_none()))
      .collect::<Vec<_>>();
    if !globals.is_empty() {
      out.push_str("\nGlobal options:\n");
      for arg in globals {
        out.push_str(&render_flag(arg.short, arg));
      }
    }
  }

  // Permission options, mirroring clap's after-help. The permission args are
  // hidden from the table above and documented in this section instead.
  if has_permission_args(cmd) {
    out.push('\n');
    out.push_str(crate::permission_help::PERMISSION_HELP);
    if cmd.name == "compile" {
      out.push_str(crate::permission_help::COMPILE_PERMISSION_HELP);
    }
  }

  // Environment variables (root help only), mirroring clap's after-help.
  if is_root {
    out.push_str(&render_env_vars());
    out.push_str(EXIT_CODES_HELP);
    out.push_str(
      "\nDocs: https://docs.ende.sh\nBugs: https://github.com/theende/ende/issues\n",
    );
  } else if let Some(docs) = cmd.docs {
    out.push_str(&format!("\nDocs: {docs}\n"));
  }

  out
}

/// (Ende only.) The usage line of a subcommand, without "Usage: ".
/// Required arguments are `<NAME>`, optional ones `[NAME]`.
pub fn usage(cmd: &CommandDef) -> String {
  // `ende init` takes a folder, or with --jsr a package and the arguments
  // for its initializer.
  if cmd.name == "init" {
    return "ende init [OPTIONS] [DIR]\n       ende init [OPTIONS] --jsr <PACKAGE> [ARGS]..."
      .to_string();
  }
  let mut out = format!("ende {} [OPTIONS]", cmd.name);
  let positionals: Vec<&ArgDef> = cmd
    .all_args()
    .filter(|a| a.positional && !a.hidden)
    .collect();
  let mut args_after = cmd.trailing_var_arg;
  for pos in &positionals {
    let name = pos.value_name.unwrap_or(pos.name).to_uppercase();
    let required = pos.required || pos.required_by_command;
    let many = matches!(pos.num_args, NumArgs::ZeroOrMore | NumArgs::OneOrMore);
    let rendered = if many && required && (pos.trailing || cmd.trailing_var_arg)
    {
      // A script or a package, then its own arguments (`ende x`).
      args_after = false;
      format!("<{name}> [ARGS]...")
    } else if pos.trailing {
      args_after = false;
      format!("[{name}]...")
    } else {
      match (pos.num_args, required) {
        (NumArgs::Exact(0), _) => continue,
        (NumArgs::ZeroOrMore, _) | (NumArgs::OneOrMore, false) => {
          format!("[{name}]...")
        }
        (NumArgs::OneOrMore, true) => format!("<{name}>..."),
        (_, true) => format!("<{name}>"),
        (_, false) => format!("[{name}]"),
      }
    };
    out.push(' ');
    out.push_str(&rendered);
  }
  // A command's own arguments, after its positionals: after `--` for a
  // command whose positional takes many values (`ende test a.ts -- -x`).
  if args_after {
    let many = positionals.last().is_some_and(|pos| {
      matches!(pos.num_args, NumArgs::ZeroOrMore | NumArgs::OneOrMore)
    });
    out.push_str(if many {
      " [-- [ARGS]...]"
    } else {
      " [ARGS]..."
    });
  }
  if !cmd.subcommands.is_empty() {
    out.push_str(" [COMMAND]");
  }
  out
}

/// (Ende only.) Whether a command is listed in the help and offered by
/// completions: `vendor` was removed and `json_reference` is internal.
pub fn is_listed(cmd: &CommandDef) -> bool {
  !matches!(cmd.name, "vendor" | "json_reference")
}

/// (Ende only.) The top-level command list, in groups. `vendor` (removed)
/// and `json_reference` (internal) aren't listed.
const COMMAND_GROUPS: &[(&str, &[&str])] = &[
  (
    "Execution",
    &["run", "serve", "watch", "task", "repl", "eval", "x"],
  ),
  (
    "Dependency management",
    &[
      "add",
      "remove",
      "install",
      "uninstall",
      "ci",
      "outdated",
      "update",
      "list",
      "why",
      "link",
      "unlink",
      "grants",
      "publish",
      "bump-version",
    ],
  ),
  (
    "Tooling",
    &[
      "bench",
      "cache",
      "check",
      "clean",
      "compile",
      "completions",
      "coverage",
      "create",
      "desktop",
      "doc",
      "fmt",
      "help",
      "info",
      "init",
      "lint",
      "lsp",
      "test",
      "transpile",
      "types",
      "upgrade",
    ],
  ),
];

fn render_command_groups(cmd: &CommandDef) -> String {
  let width = COMMAND_GROUPS
    .iter()
    .flat_map(|(_, names)| names.iter())
    .map(|name| name.len())
    .max()
    .unwrap_or(0);
  let mut out = String::new();
  for (heading, names) in COMMAND_GROUPS {
    out.push_str(&format!("  {heading}:\n"));
    for sub in names.iter().filter_map(|name| cmd.find_subcommand(name)) {
      // Only use the first line of about text in the commands table
      let short_about = sub.about.lines().next().unwrap_or("");
      out.push_str(&format!("    {:<width$}  {}\n", sub.name, short_about));
    }
  }
  out
}

/// One row of an options table. The description starts in column 26, on
/// the next line when the flag is too long to leave room for it.
fn render_flag(short: Option<char>, arg: &ArgDef) -> String {
  let mut flag_str = String::new();
  if let Some(short) = short {
    flag_str.push_str(&format!("-{short}"));
    if arg.long.is_some() {
      flag_str.push_str(", ");
    }
  } else {
    flag_str.push_str("    ");
  }
  if let Some(long) = arg.long {
    flag_str.push_str(&format!("--{long}"));
    match arg.num_args {
      NumArgs::Exact(0) => {}
      NumArgs::Optional => {
        let vn = arg.value_name.unwrap_or("VALUE");
        if arg.require_equals {
          flag_str.push_str(&format!("[=<{vn}>]"));
        } else {
          flag_str.push_str(&format!(" [<{vn}>]"));
        }
      }
      NumArgs::ZeroOrMore => {
        let vn = arg.value_name.unwrap_or("VALUE");
        if arg.require_equals {
          flag_str.push_str(&format!("[={vn}...]"));
        } else {
          flag_str.push_str(&format!(" [{vn}...]"));
        }
      }
      _ => {
        let vn = arg.value_name.unwrap_or("VALUE");
        flag_str.push_str(&format!(" <{vn}>"));
      }
    }
  }
  // (Ende only.) A flag with a fixed set of values lists them, as clap did.
  let mut help = arg.help.to_string();
  if let Some(ValueParser::Choices(choices)) = arg.value_parser
    && !help.contains("possible values")
  {
    if !help.is_empty() {
      help.push(' ');
    }
    help.push_str(&format!("[possible values: {}]", choices.join(", ")));
  }
  let help_lines: Vec<&str> = help.split('\n').collect();
  let mut out = String::new();
  if flag_str.len() > 22 {
    out.push_str(&format!("  {flag_str}\n"));
    for line in &help_lines {
      out.push_str(&format!("{:26}{}\n", "", line));
    }
  } else {
    out.push_str(&format!("  {:<22}  {}\n", flag_str, help_lines[0]));
    for rest_line in &help_lines[1..] {
      // Indent to the description column; any further indentation is
      // baked into the help string itself (as it was for clap).
      out.push_str(&format!("{:26}{}\n", "", rest_line));
    }
  }
  out
}

/// `args` with the repeats left out (a command can list an arg group twice).
fn unique_args<'a>(args: impl Iterator<Item = &'a ArgDef>) -> Vec<&'a ArgDef> {
  let mut seen = Vec::new();
  args
    .filter(|a| {
      let new = !seen.contains(&a.name);
      seen.push(a.name);
      new
    })
    .collect()
}

fn is_internal_arg(arg: &ArgDef) -> bool {
  arg.help.is_empty()
    || arg.long.is_some_and(|long| long.ends_with("-do-not-use"))
}

fn is_unstable_arg(arg: &ArgDef) -> bool {
  arg.long.is_some_and(|long| long.starts_with("unstable"))
}

fn is_permission_arg(arg: &ArgDef) -> bool {
  crate::defs::PERMISSION_ARGS
    .iter()
    .any(|p| std::ptr::eq(p, arg))
}

/// (Ende only.) Wrap one line of help to `width` columns. A table row (a
/// label, two or more spaces, then a description) wraps under its
/// description; any other line wraps under its own indent. A word longer
/// than the room left is never broken, so URLs and commands stay whole.
pub(crate) fn wrap_line(line: &str, width: usize) -> String {
  if line.chars().count() <= width {
    return line.to_string();
  }
  let text_start = table_column(line).unwrap_or_else(|| leading_spaces(line));
  let (head, rest) = line.split_at(text_start);
  let mut out = String::new();
  let mut current = head.to_string();
  let mut current_len = head.chars().count();
  let mut at_line_start = true;
  for word in rest.split(' ') {
    let word_len = word.chars().count();
    // A word that fits on no line stays where it is: breaking before it
    // would only strand the word in front (`(e.g.`).
    if !at_line_start
      && current_len + 1 + word_len > width
      && text_start + word_len <= width
    {
      out.push_str(current.trim_end());
      out.push('\n');
      current = " ".repeat(text_start);
      current_len = text_start;
      at_line_start = true;
    }
    if at_line_start {
      if word.is_empty() {
        continue;
      }
      current.push_str(word);
      current_len += word_len;
      at_line_start = false;
    } else {
      current.push(' ');
      current.push_str(word);
      current_len += 1 + word_len;
    }
  }
  out.push_str(current.trim_end());
  out
}

fn leading_spaces(line: &str) -> usize {
  line.len() - line.trim_start_matches(' ').len()
}

/// (Ende only.) Where a table row's description starts: after its label and
/// a gap of two or more spaces. Only a row that starts near the margin is a
/// table row (an option with no short flag starts at 6): a continuation
/// line may hold two spaces of its own (`--allow-read  |  --allow-read=`).
fn table_column(line: &str) -> Option<usize> {
  let leading = leading_spaces(line);
  if leading > 6 {
    return None;
  }
  let gap_start = leading + line[leading..].find("  ")?;
  let spaces =
    line[gap_start..].len() - line[gap_start..].trim_start_matches(' ').len();
  (gap_start + spaces < line.len()).then_some(gap_start + spaces)
}

/// Whether this command accepts the shared permission args, and so should get
/// the "Permission options" section.
fn has_permission_args(cmd: &CommandDef) -> bool {
  cmd
    .arg_groups
    .iter()
    .any(|g| std::ptr::eq(g.as_ptr(), crate::defs::PERMISSION_ARGS.as_ptr()))
}

/// (Ende only.) The exit codes, at the end of `ende --help`.
const EXIT_CODES_HELP: &str = "
Exit codes:
  0    Success
  1    A failure while running: an uncaught error, failed tests, lint or
       format problems, or type errors
  2    A usage error: an unknown command or flag, or a missing or bad value
  70   An unstable API was used without its --unstable-* flag
  130  Interrupted (Ctrl-C)
A program's own exit code (Ende.exit(n)) and a task's exit code pass
through unchanged.
";

/// Render the "Environment variables" section documented in `ende --help`.
fn render_env_vars() -> String {
  use crate::env_vars::ENV_VARS;
  let mut out = String::from(
    "\nEnvironment variables:\nDocs: https://docs.ende.sh/go/env-vars\nDeprecated DENO_* names still work, with a warning, except DENO_DIR, DENO_INSTALL_ROOT, DENO_COVERAGE_DIR, DENO_REPL_HISTORY and DENO_AUDIT_PERMISSIONS, which are ignored.\n\n",
  );
  // (Ende only.) Two spaces after the longest name, so wrapped lines know
  // where its description starts.
  let width = ENV_VARS.iter().map(|v| v.name.len()).max().unwrap_or(0) + 2;
  let entries: Vec<String> = ENV_VARS
    .iter()
    .map(|var| {
      let indent = " ".repeat(width);
      // (Ende only.) One paragraph, which `wrap_line` wraps to the width.
      let desc = var.description.replace('\n', " ");
      let mut entry = format!(
        "  {}{}{}",
        var.name,
        " ".repeat(width - var.name.len()),
        desc
      );
      if let Some(example) = var.example {
        entry.push_str(&format!("\n  {} {}", indent, example));
      }
      entry
    })
    .collect();
  out.push_str(&entries.join("\n"));
  out.push('\n');
  out
}

/// Render help for the root command when called with `ende --help`.
pub fn render_root_help(cmd: &CommandDef) -> String {
  render_help(cmd)
}

/// Find a subcommand by name in the root and render its help.
pub fn render_subcommand_help(root: &CommandDef, name: &str) -> Option<String> {
  root.find_subcommand(name).map(render_help)
}
