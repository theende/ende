// Copyright 2018-2026 the Deno authors. MIT license.
use std::fmt;

use crate::CommandDef;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliErrorKind {
  /// An unknown flag was passed.
  UnknownFlag,
  /// An unknown subcommand was passed. Produced by the CLI when a bare
  /// `ende <word>` fails to run as a script and `<word>` looks like a typo of
  /// a real subcommand.
  UnknownSubcommand,
  /// A required argument is missing.
  MissingRequired,
  /// A flag expected a value but didn't get one.
  MissingValue,
  /// An invalid value was provided.
  InvalidValue,
  /// --version was requested.
  DisplayVersion,
  /// --help was requested.
  DisplayHelp,
  /// Too many values for an argument.
  TooManyValues,
  /// Unexpected positional argument.
  UnexpectedPositional,
}

#[derive(Debug, Clone)]
pub struct CliError {
  pub kind: CliErrorKind,
  pub message: String,
  pub suggestion: Option<String>,
  /// (Ende only.) For an unknown command, the word, so the CLI can say
  /// whether a file or a task of that name exists (it can see the disk;
  /// the parser can't).
  pub unknown_command: Option<String>,
}

impl CliError {
  pub fn new(kind: CliErrorKind, message: impl Into<String>) -> Self {
    Self {
      kind,
      message: message.into(),
      suggestion: None,
      unknown_command: None,
    }
  }

  pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
    self.suggestion = Some(suggestion.into());
    self
  }

  pub fn unknown_flag(flag: &str, command: &CommandDef) -> Self {
    let mut err = Self::new(
      CliErrorKind::UnknownFlag,
      format!("unexpected argument '{flag}' found"),
    );

    // A removed flag gets a "not supported" tip instead of a misleading
    // suggestion; otherwise find the closest match via Levenshtein distance.
    let name = flag.split_once('=').map_or(flag, |(name, _)| name);
    if let Some(tip) = crate::convert::removed_flag_tip(name, command) {
      err.suggestion = Some(tip);
    } else if let Some(suggestion) = find_closest_flag(flag, command) {
      err.suggestion =
        Some(format!("a similar argument exists: '{suggestion}'"));
    }

    err
  }

  pub fn missing_value(flag: &str) -> Self {
    Self::new(
      CliErrorKind::MissingValue,
      format!("a value is required for '{flag}' but none was supplied"),
    )
  }
}

impl fmt::Display for CliError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "error: {}", self.message)?;
    if let Some(ref suggestion) = self.suggestion {
      write!(f, "\n\n  tip: {suggestion}")?;
    }
    Ok(())
  }
}

impl std::error::Error for CliError {}

// originally copied from clap, https://github.com/clap-rs/clap/blob/4e1a565b8adb4f2ad74a9631565574767fdc37ae/clap_builder/src/parser/features/suggestions.rs#L11-L26
// (Ende only.) Moved here from cli/args/flags.rs, so the parser can suggest
// a subcommand for a bare word.
pub fn did_you_mean<T, I>(v: &str, possible_values: I) -> Vec<String>
where
  T: AsRef<str>,
  I: IntoIterator<Item = T>,
{
  let mut candidates: Vec<(f64, String)> = possible_values
    .into_iter()
    // GH #4660: using `jaro` because `jaro_winkler` implementation in `strsim-rs` is wrong
    // causing strings with common prefix >=10 to be considered perfectly similar
    .map(|pv| (strsim::jaro(v, pv.as_ref()), pv.as_ref().to_owned()))
    // Confidence of 0.7 so that bar -> baz is suggested
    .filter(|(confidence, _)| *confidence > 0.8)
    .collect();
  // (Ende only.) The closest match first (clap sorted it last and took it
  // from the end): `instal` suggests 'install' before 'uninstall'.
  candidates
    .sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
  candidates.into_iter().map(|(_, pv)| pv).collect()
}

/// (Ende only.) Whether `word` spells out the command `name`, as `format`
/// does `fmt`: both start with the same letter and the command's letters
/// appear in `word` in order.
fn spells_out(word: &str, name: &str) -> bool {
  let mut letters = word.chars();
  name.len() >= 3
    && name.chars().next() == word.chars().next()
    && name.chars().all(|c| letters.any(|w| w == c))
}

/// (Ende only.) `word` as the shell needs it: single-quoted when it has
/// anything but letters, digits and `_@%+=:,./-`.
pub fn shell_quote(word: &str) -> String {
  let plain = !word.is_empty()
    && word
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
  if plain {
    word.to_string()
  } else {
    format!("'{}'", word.replace('\'', "'\\''"))
  }
}

/// (Ende only.) The tip for a word that might be a file with no extension.
pub fn run_a_file_tip(word: &str) -> String {
  format!(
    "to run a file named '{word}', use `ende {}` or `ende run {}`",
    shell_quote(&format!("./{word}")),
    shell_quote(word),
  )
}

/// (Ende only.) The error for `ende <word>` when the word is neither a
/// command nor a script: it suggests a close command, then `tip` (how to
/// run a file of that name, or what the CLI found on disk).
pub fn unknown_command(
  word: &str,
  root: &CommandDef,
  tip: Option<String>,
) -> CliError {
  let names = root.subcommands.iter().map(|command| command.name);
  let lowercased = word.to_lowercase();
  let mut suggestions = did_you_mean(&lowercased, names.clone());
  if suggestions.is_empty() {
    suggestions = names
      .filter(|name| spells_out(&lowercased, name))
      .map(str::to_string)
      .collect();
  }
  let quoted = suggestions
    .iter()
    .map(|s| format!("'{s}'"))
    .collect::<Vec<_>>()
    .join(", ");
  let similar = match suggestions.len() {
    0 => None,
    1 => Some(format!("a similar command exists: {quoted}")),
    _ => Some(format!("some similar commands exist: {quoted}")),
  };
  let tips = similar.into_iter().chain(tip).collect::<Vec<_>>();
  let mut err = CliError::new(
    CliErrorKind::UnknownSubcommand,
    format!("unknown command '{word}'"),
  );
  if !tips.is_empty() {
    err = err.with_suggestion(tips.join("\n  tip: "));
  }
  err
}

/// Levenshtein distance between two strings.
fn levenshtein(a: &str, b: &str) -> usize {
  let a_len = a.len();
  let b_len = b.len();

  if a_len == 0 {
    return b_len;
  }
  if b_len == 0 {
    return a_len;
  }

  let mut prev_row: Vec<usize> = (0..=b_len).collect();
  let mut curr_row = vec![0; b_len + 1];

  for (i, a_char) in a.chars().enumerate() {
    curr_row[0] = i + 1;
    for (j, b_char) in b.chars().enumerate() {
      let cost = if a_char == b_char { 0 } else { 1 };
      curr_row[j + 1] = (prev_row[j + 1] + 1)
        .min(curr_row[j] + 1)
        .min(prev_row[j] + cost);
    }
    std::mem::swap(&mut prev_row, &mut curr_row);
  }

  prev_row[b_len]
}

/// Find the closest matching flag name for suggestions.
fn find_closest_flag(input: &str, command: &CommandDef) -> Option<String> {
  // Strip leading dashes for comparison
  let input_stripped = input.trim_start_matches('-');

  let mut best: Option<(usize, String)> = None;

  for arg in command.all_args() {
    if let Some(long) = arg.long {
      let dist = levenshtein(input_stripped, long);
      let threshold = (long.len() / 3).max(2);
      if dist <= threshold && best.as_ref().is_none_or(|(d, _)| dist < *d) {
        best = Some((dist, format!("--{long}")));
      }
    }
  }

  best.map(|(_, s)| s)
}
