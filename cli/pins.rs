// Copyright 2018-2026 the Ende authors. MIT license.

//! Lockfile pins of what ende.json lets run in a sandbox: extensions (the
//! `extensions` section) and `isolate` rules (the `isolate` section). Both
//! work the same way:
//!
//! - Trust on first use: the first run records the pin and says so, even
//!   with `--quiet`, so a record is never silent.
//! - A run whose pin differs from the approved one is refused until
//!   `ende install` approves the change: it shows each change and asks, or
//!   takes `--yes`; without a terminal it refuses. `--frozen` refuses any
//!   write, a first record included.
//! - `--no-lock` runs unpinned, with a warning; a lockfile turned off in
//!   the config (`"lock": false`) is an error.

use deno_error::JsErrorBox;
use ende_core::error::AnyError;
use ende_lockfile::Lockfile;
use ende_runtime::ende_permissions::PermissionsOptions;

use crate::args::CliLockfile;

/// Something the lockfile pins: one extension or one `isolate` rule, as it
/// is now.
pub trait Pinned {
  /// What the lockfile records about it.
  type Entry: Clone + PartialEq;

  /// What a change to one is called in the `ende install` prompt, such as
  /// "extension".
  const KIND: &'static str;
  /// Many of them, for the error about a lockfile turned off.
  const PLURAL: &'static str;
  /// What its pin covers, for the warnings and errors about running
  /// without one, such as "its code, manifest or grant".
  const PINNED_PARTS: &'static str;
  /// What the lockfile protects, for the error about a lockfile turned
  /// off, such as "its code and permissions".
  const PROTECTS: &'static str;

  /// Its name in a sentence, such as `extension "@acme/fmt"`.
  fn name(&self) -> String;
  /// Its name at the start of a sentence, such as `Extension "@acme/fmt"`.
  fn title(&self) -> String;
  /// What it runs with, for the notices.
  fn options(&self) -> &PermissionsOptions;
  /// Its approved pin, if any.
  fn approved(&self, lockfile: &Lockfile) -> Option<Self::Entry>;
  /// Records `entry` as its approved pin.
  fn record(&self, lockfile: &mut Lockfile, entry: Self::Entry);
  /// What to record now: its pin as it is, merged into `approved` where
  /// what is new needs no approval.
  fn pin(&self, approved: Option<&Self::Entry>) -> Self::Entry;
  /// What needs approval since `approved` (`None` before a first record);
  /// empty when nothing does.
  fn changed_parts(&self, approved: Option<&Self::Entry>) -> Vec<String>;
  /// The change `ende install` asks about: each part that changed, old and
  /// new.
  fn describe_change(&self, approved: Option<&Self::Entry>) -> String;
  /// The command that approves what [`Self::changed_parts`] names.
  fn approve_command(&self) -> String {
    "ende install".to_string()
  }
  /// (Ende only.) The command that approves the change locally when `ende
  /// ci` refuses it, which knows no entry points.
  fn ci_approve_command(&self) -> String {
    self.approve_command()
  }
  /// Whether recording it prints the notice.
  fn notice(&self) -> bool {
    true
  }
  /// (Ende only.) The command that records it before a first run, when
  /// that isn't plain `ende install` (which records every extension but no
  /// `isolate` rule's run). A frozen first run names it.
  fn first_record_command(&self) -> Option<String> {
    None
  }
}

/// Errors if the lockfile approved `item` differently. A first run (or
/// what needs no approval) is recorded, with a notice.
pub fn check_pin<P: Pinned>(
  item: &P,
  lockfile: Option<&CliLockfile>,
  no_lock_flag: bool,
) -> Result<(), JsErrorBox> {
  let Some(lockfile) = lockfile else {
    if no_lock_flag {
      // The user's own opt-out, so it runs; shown even with --quiet.
      #[allow(clippy::print_stderr, reason = "must show even with --quiet")]
      {
        eprintln!(
          "{} {} runs unpinned: --no-lock turned off the lockfile, so changes to {} aren't checked.",
          crate::colors::yellow("Warning"),
          item.title(),
          P::PINNED_PARTS,
        );
      }
      return Ok(());
    }
    return Err(JsErrorBox::type_error(format!(
      "{} needs a lockfile, which pins {}, but the lockfile is turned off (\"lock\": false in the config). Turn it back on, or pass --no-lock to run {} unpinned.",
      item.title(),
      P::PROTECTS,
      P::PLURAL,
    )));
  };
  let approved = item.approved(&lockfile.lock());
  let parts = item.changed_parts(approved.as_ref());
  if !parts.is_empty() {
    let what = if approved.is_some() {
      format!("changed since {} approved it", lockfile_name(lockfile))
    } else {
      format!(
        "needs approval before {} records it",
        lockfile_name(lockfile)
      )
    };
    return Err(JsErrorBox::type_error(format!(
      "{} {what}: {}. Run `{}` to review the change and approve it.",
      item.title(),
      parts.join(", "),
      item.approve_command(),
    )));
  }
  let pin = item.pin(approved.as_ref());
  if approved.as_ref() != Some(&pin) {
    // (Ende only.) The lockfile's own error would say `ende install`,
    // which doesn't record this.
    if approved.is_none()
      && lockfile.is_frozen()
      && let Some(command) = item.first_record_command()
    {
      return Err(JsErrorBox::type_error(format!(
        "{} isn't recorded in {}, and the lockfile is frozen (--frozen, or lock.frozen in ende.json), so this run can't record it. Run `{command} --frozen=false` to record it, or rerun with --frozen=false.",
        item.title(),
        lockfile_name(lockfile),
      )));
    }
    item.record(&mut lockfile.lock(), pin);
    lockfile.write_if_changed().map_err(JsErrorBox::from_err)?;
    print_recorded_notice(item, lockfile);
  }
  Ok(())
}

/// How `ende install` may get an approval. (Ende only.)
#[derive(Clone, Copy, Debug)]
pub struct Approval {
  /// `--yes`: approve without asking.
  pub yes: bool,
  /// `--no-prompt` or `ENDE_NO_PROMPT`: never ask.
  pub no_prompt: bool,
  /// `ende ci`, which never writes the lockfile: approvals are made
  /// locally and committed.
  pub ci: bool,
}

impl Approval {
  pub fn new(yes: bool, flags: &crate::args::Flags) -> Self {
    Self {
      yes,
      no_prompt: crate::args::resolve_no_prompt(&flags.permissions),
      ci: matches!(flags.subcommand, crate::args::EndeSubcommand::Ci(_)),
    }
  }
}

/// What `ende install` does about changes that need approval. (Ende only.)
#[derive(Debug, PartialEq, Eq)]
enum Asking {
  /// `--yes` approved them.
  Approved,
  /// Ask in the terminal.
  Prompt,
  Refuse(Refusal),
}

/// Why `ende install` can't ask. (Ende only.)
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
  /// `ende ci`: the approval is made with a local `ende install`.
  Ci,
  /// The lockfile is frozen, so an approval can't be written.
  Frozen,
  /// `--no-prompt` or `ENDE_NO_PROMPT`.
  NoPrompt,
  /// Stdin or stderr isn't a terminal.
  NoTerminal,
}

/// `--yes` approves without asking, frozen or not (a frozen lockfile's write
/// says why it fails). Without it a frozen lockfile can't take the approval,
/// so that is refused first, then `--no-prompt`; the prompt needs a terminal
/// on both stdin (to answer) and stderr (to ask), whatever the log level.
fn how_to_ask(
  approval: Approval,
  frozen: bool,
  stdin_is_terminal: bool,
  stderr_is_terminal: bool,
) -> Asking {
  if approval.yes {
    Asking::Approved
  } else if approval.ci {
    Asking::Refuse(Refusal::Ci)
  } else if frozen {
    Asking::Refuse(Refusal::Frozen)
  } else if approval.no_prompt {
    Asking::Refuse(Refusal::NoPrompt)
  } else if !(stdin_is_terminal && stderr_is_terminal) {
    Asking::Refuse(Refusal::NoTerminal)
  } else {
    Asking::Prompt
  }
}

/// The error for changes that can't be approved: `commands` are what
/// approves them (see [`Pinned::approve_command`]), once each.
fn refusal_message(
  refusal: &Refusal,
  kind: &str,
  commands: &[String],
  lockfile: &str,
  keep_unfrozen: bool,
) -> String {
  // The config freezes the lockfile whatever was passed, so each command
  // that follows needs `--frozen=false` again.
  let unfrozen = if keep_unfrozen { " --frozen=false" } else { "" };
  let quoted = |suffix: &str| {
    commands
      .iter()
      .map(|command| format!("`{command}{suffix}`"))
      .collect::<Vec<_>>()
      .join(" and ")
  };
  let kind = capitalized(kind);
  match refusal {
    Refusal::Ci => format!(
      "{kind} changes need approval, which writes {lockfile}, and `ende ci` never writes it. Run {} locally to review and approve them, then commit {lockfile}. No changes were approved.",
      quoted(unfrozen),
    ),
    Refusal::Frozen => format!(
      "{kind} changes need approval, which writes {lockfile}, but the lockfile is frozen (--frozen, or lock.frozen in ende.json). Run {} where Ende can ask (stdin and stderr on a terminal), or {} to approve them. No changes were approved.",
      quoted(" --frozen=false"),
      quoted(" --frozen=false --yes"),
    ),
    Refusal::NoPrompt => format!(
      "{kind} changes need approval, and --no-prompt (or ENDE_NO_PROMPT) turns the question off: run {} to approve them. No changes were approved.",
      quoted(&format!("{unfrozen} --yes")),
    ),
    Refusal::NoTerminal => format!(
      "{kind} changes need approval: run {} where Ende can ask (stdin and stderr on a terminal) to review them, or {} to approve them. No changes were approved.",
      quoted(unfrozen),
      quoted(&format!("{unfrozen} --yes")),
    ),
  }
}

/// `ende install`: records new items and asks before recording changes to
/// approved ones. `approval.yes` approves them without asking; otherwise
/// changes are asked about in a terminal (see [`how_to_ask`]) and refused
/// where that isn't possible.
pub fn approve_changes<P: Pinned>(
  items: Vec<P>,
  lockfile: &CliLockfile,
  approval: Approval,
) -> Result<(), AnyError> {
  let mut changed = Vec::new();
  let mut recorded = Vec::new();
  for item in items {
    let approved = item.approved(&lockfile.lock());
    if !item.changed_parts(approved.as_ref()).is_empty() {
      changed.push((item, approved));
      continue;
    }
    let pin = item.pin(approved.as_ref());
    if approved.as_ref() != Some(&pin) {
      item.record(&mut lockfile.lock(), pin);
      recorded.push(item);
    }
  }
  if changed.is_empty() {
    return write_and_report(lockfile, &[], &recorded);
  }
  use std::io::IsTerminal;
  let asking = how_to_ask(
    approval,
    lockfile.is_frozen(),
    std::io::stdin().is_terminal(),
    std::io::stderr().is_terminal(),
  );
  for (item, approved) in &changed {
    let description = item.describe_change(approved.as_ref());
    if asking != Asking::Approved {
      // What is being approved, or refused, shows even with --quiet.
      #[allow(clippy::print_stderr, reason = "must show even with --quiet")]
      {
        eprintln!("{description}");
      }
    } else {
      log::info!("{description}");
    }
  }
  // The change is shown even when it can't be approved, so the refusal
  // says what was refused.
  if let Asking::Refuse(refusal) = &asking {
    return Err(refused::<P>(refusal, &changed, lockfile).into());
  }
  if asking == Asking::Prompt {
    match crate::util::console::confirm_or_cancel(
      crate::util::console::ConfirmOptions {
        message: format!("Approve these {} changes?", P::KIND),
        default: false,
      },
    ) {
      Some(crate::util::console::Confirmation::Answer(true)) => {}
      Some(crate::util::console::Confirmation::Answer(false)) => {
        return Err(
          JsErrorBox::type_error(format!(
            "{} changes not approved.",
            capitalized(P::KIND),
          ))
          .into(),
        );
      }
      Some(crate::util::console::Confirmation::Cancelled) => {
        #[allow(clippy::print_stderr, reason = "must show even with --quiet")]
        {
          // Not "ende.lock was not changed": caching what `ende install`
          // installs may have written it already.
          eprintln!("Cancelled. No changes were approved.");
        }
        // 128 + SIGINT, as if the interrupt had not been caught.
        ende_runtime::exit(130);
      }
      // Couldn't ask after all (no console size, say).
      None => {
        return Err(
          refused::<P>(&Refusal::NoTerminal, &changed, lockfile).into(),
        );
      }
    }
  }
  let mut approved_items = Vec::with_capacity(changed.len());
  for (item, approved) in changed {
    let pin = item.pin(approved.as_ref());
    item.record(&mut lockfile.lock(), pin);
    approved_items.push(item);
  }
  write_and_report(lockfile, &approved_items, &recorded)
}

/// The error for changes that can't be approved: each distinct command that
/// approves them, from the items.
fn refused<P: Pinned>(
  refusal: &Refusal,
  changed: &[(P, Option<P::Entry>)],
  lockfile: &CliLockfile,
) -> JsErrorBox {
  let mut commands = Vec::new();
  for (item, _) in changed {
    let command = if matches!(refusal, Refusal::Ci) {
      item.ci_approve_command()
    } else {
      item.approve_command()
    };
    if !commands.contains(&command) {
      commands.push(command);
    }
  }
  JsErrorBox::type_error(refusal_message(
    refusal,
    P::KIND,
    &commands,
    &lockfile_name(lockfile),
    lockfile.is_frozen_by_config(),
  ))
}

/// Writes what `ende install` recorded, then says so: one line per approved
/// change and per new item. Nothing is said if the write fails (for example
/// with `--frozen`).
fn write_and_report<P: Pinned>(
  lockfile: &CliLockfile,
  approved: &[P],
  recorded: &[P],
) -> Result<(), AnyError> {
  lockfile.write_if_changed()?;
  for item in approved {
    log::info!(
      "Recorded the approved changes to {} in {}.",
      item.name(),
      lockfile_name(lockfile)
    );
  }
  for item in recorded {
    print_recorded_notice(item, lockfile);
  }
  Ok(())
}

/// Prints the line for an item first recorded in the lockfile (or recorded
/// again after its pin was lost). It is shown even with --quiet: a record
/// is the visible sign that a pin was reset, so it is never silent.
fn print_recorded_notice<P: Pinned>(item: &P, lockfile: &CliLockfile) {
  if !item.notice() {
    return;
  }
  #[allow(clippy::print_stderr, reason = "must show even with --quiet")]
  {
    eprintln!(
      "Recorded {} in {}; it will run with: {}",
      item.name(),
      lockfile_name(lockfile),
      describe_permissions(item.options())
    );
  }
}

/// A one-line summary of effective permissions, like
/// `read /data; net api.example.com`.
pub fn describe_permissions(options: &PermissionsOptions) -> String {
  let kinds = [
    ("read", &options.allow_read),
    ("write", &options.allow_write),
    ("net", &options.allow_net),
    ("env", &options.allow_env),
    ("run", &options.allow_run),
    ("ffi", &options.allow_ffi),
    ("sys", &options.allow_sys),
    ("import", &options.allow_import),
  ];
  let parts = kinds
    .iter()
    .filter_map(|(kind, allow)| {
      let allow = allow.as_ref()?;
      Some(if allow.is_empty() && *kind == "write" {
        // Ende fences scoped writes off from the app's code (see
        // `ende_permissions::check_code_load`); everything can't be.
        "write (all; can escape: it can change the app's code)".to_string()
      } else if allow.is_empty() {
        format!("{kind} (all)")
      } else {
        format!("{kind} {}", allow.join(", "))
      })
    })
    .collect::<Vec<_>>();
  if parts.is_empty() {
    "no permissions".to_string()
  } else {
    parts.join("; ")
  }
}

pub fn lockfile_name(lockfile: &CliLockfile) -> String {
  lockfile
    .filename
    .file_name()
    .map(|name| name.to_string_lossy().into_owned())
    .unwrap_or_else(|| "the lockfile".to_string())
}

fn capitalized(text: &str) -> String {
  let mut chars = text.chars();
  match chars.next() {
    Some(first) => first.to_uppercase().chain(chars).collect(),
    None => String::new(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const ASK: Approval = Approval {
    yes: false,
    no_prompt: false,
    ci: false,
  };

  #[test]
  fn asks_only_with_a_terminal_on_stdin_and_stderr() {
    assert_eq!(how_to_ask(ASK, false, true, true), Asking::Prompt);
    assert_eq!(
      how_to_ask(ASK, false, false, true),
      Asking::Refuse(Refusal::NoTerminal)
    );
    assert_eq!(
      how_to_ask(ASK, false, true, false),
      Asking::Refuse(Refusal::NoTerminal)
    );
  }

  #[test]
  fn yes_approves_without_asking() {
    let yes = Approval { yes: true, ..ASK };
    assert_eq!(how_to_ask(yes, false, false, false), Asking::Approved);
    assert_eq!(how_to_ask(yes, false, true, true), Asking::Approved);
    // frozen: the write says why it fails
    assert_eq!(how_to_ask(yes, true, true, true), Asking::Approved);
  }

  #[test]
  fn no_prompt_never_asks() {
    let no_prompt = Approval {
      no_prompt: true,
      ..ASK
    };
    assert_eq!(
      how_to_ask(no_prompt, false, true, true),
      Asking::Refuse(Refusal::NoPrompt)
    );
  }

  #[test]
  fn frozen_is_checked_before_asking() {
    assert_eq!(
      how_to_ask(ASK, true, true, true),
      Asking::Refuse(Refusal::Frozen)
    );
    let no_prompt = Approval {
      no_prompt: true,
      ..ASK
    };
    assert_eq!(
      how_to_ask(no_prompt, true, true, true),
      Asking::Refuse(Refusal::Frozen)
    );
  }

  #[test]
  fn refusals_name_the_command_that_approves() {
    let commands = vec!["ende install --entrypoint main.ts".to_string()];
    assert_eq!(
      refusal_message(
        &Refusal::NoTerminal,
        "isolate rule",
        &commands,
        "ende.lock",
        false
      ),
      "Isolate rule changes need approval: run `ende install --entrypoint main.ts` where Ende can ask (stdin and stderr on a terminal) to review them, or `ende install --entrypoint main.ts --yes` to approve them. No changes were approved."
    );
    assert_eq!(
      refusal_message(
        &Refusal::NoPrompt,
        "extension",
        &commands,
        "ende.lock",
        false
      ),
      "Extension changes need approval, and --no-prompt (or ENDE_NO_PROMPT) turns the question off: run `ende install --entrypoint main.ts --yes` to approve them. No changes were approved."
    );
  }

  // A frozen lockfile (by --frozen or the config) can't take the approval,
  // and `--frozen=false` is carried into each command that follows.
  #[test]
  fn the_frozen_refusal_carries_frozen_false_into_every_command() {
    let commands = vec!["ende install --entrypoint main.ts".to_string()];
    assert_eq!(
      refusal_message(
        &Refusal::Frozen,
        "extension",
        &commands,
        "ende.lock",
        false
      ),
      "Extension changes need approval, which writes ende.lock, but the lockfile is frozen (--frozen, or lock.frozen in ende.json). Run `ende install --entrypoint main.ts --frozen=false` where Ende can ask (stdin and stderr on a terminal), or `ende install --entrypoint main.ts --frozen=false --yes` to approve them. No changes were approved."
    );
  }

  // A user who passed `--frozen=false` with no terminal is told to run the
  // command again; without the flag the config would freeze it again.
  #[test]
  fn refusals_keep_frozen_false_when_the_config_freezes_the_lockfile() {
    let commands = vec!["ende install".to_string()];
    assert_eq!(
      refusal_message(
        &Refusal::NoTerminal,
        "extension",
        &commands,
        "ende.lock",
        true
      ),
      "Extension changes need approval: run `ende install --frozen=false` where Ende can ask (stdin and stderr on a terminal) to review them, or `ende install --frozen=false --yes` to approve them. No changes were approved."
    );
    assert_eq!(
      refusal_message(
        &Refusal::NoPrompt,
        "extension",
        &commands,
        "ende.lock",
        true
      ),
      "Extension changes need approval, and --no-prompt (or ENDE_NO_PROMPT) turns the question off: run `ende install --frozen=false --yes` to approve them. No changes were approved."
    );
  }

  // `ende ci` never writes the lockfile, so it can't take `--frozen=false`
  // or `--yes`: the approval is made locally and committed.
  #[test]
  fn ci_refuses_before_anything_else() {
    let ci = Approval { ci: true, ..ASK };
    assert_eq!(
      how_to_ask(ci, true, true, true),
      Asking::Refuse(Refusal::Ci)
    );
    assert_eq!(
      how_to_ask(ci, true, false, false),
      Asking::Refuse(Refusal::Ci)
    );
  }

  #[test]
  fn the_ci_refusal_points_to_a_local_install() {
    assert_eq!(
      refusal_message(
        &Refusal::Ci,
        "isolate rule",
        &["ende install --entrypoint <entry>".to_string()],
        "ende.lock",
        false
      ),
      "Isolate rule changes need approval, which writes ende.lock, and `ende ci` never writes it. Run `ende install --entrypoint <entry>` locally to review and approve them, then commit ende.lock. No changes were approved."
    );
    // The config freezes the lockfile for the local run too.
    assert_eq!(
      refusal_message(
        &Refusal::Ci,
        "extension",
        &["ende install".to_string()],
        "ende.lock",
        true
      ),
      "Extension changes need approval, which writes ende.lock, and `ende ci` never writes it. Run `ende install --frozen=false` locally to review and approve them, then commit ende.lock. No changes were approved."
    );
  }

  #[test]
  fn refusals_name_every_command_once_each() {
    let commands = vec![
      "ende install".to_string(),
      "ende install --entrypoint main.ts".to_string(),
    ];
    assert_eq!(
      refusal_message(
        &Refusal::NoPrompt,
        "isolate rule",
        &commands,
        "ende.lock",
        false
      ),
      "Isolate rule changes need approval, and --no-prompt (or ENDE_NO_PROMPT) turns the question off: run `ende install --yes` and `ende install --entrypoint main.ts --yes` to approve them. No changes were approved."
    );
  }
}
