// Copyright 2026 the Ende authors. MIT license.

//! (Ende only.) When output gets colour. Upstream only reads `NO_COLOR` and
//! `FORCE_COLOR`, and colours anything piped. Here the user's settings and
//! the terminal decide, for each stream: `console.log` follows stdout,
//! `console.error` follows stderr. Ende's own output has one switch
//! (`deno_terminal`'s), which is on only when both streams get colour.

use std::ffi::OsStr;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering;

/// Whether color is off by the user's choice: `--no-color`, a non-empty
/// `ENDE_NO_COLOR`, or `FORCE_COLOR=0` (upstream treats any `FORCE_COLOR`
/// as "force on", `0` included). `NO_COLOR` is read by `deno_terminal`
/// itself.
pub fn color_is_off(
  no_color_flag: bool,
  ende_no_color: Option<&OsStr>,
  force_color: Option<&OsStr>,
) -> bool {
  no_color_flag
    || ende_no_color.is_some_and(|value| !value.is_empty())
    || force_color.is_some_and(|value| value == "0")
}

/// Whether color is on after the user's settings: it was on before them
/// (`initial`: what `NO_COLOR` and `FORCE_COLOR` made it) and none of them
/// turns it off. Deciding from `initial` each time lets a later,
/// better-informed call undo an earlier guess.
pub fn color_after(initial: bool, off_by_the_user: bool) -> bool {
  initial && !off_by_the_user
}

/// Whether `TERM` names a terminal that can't move the cursor or show
/// colour.
pub fn is_dumb_terminal(term: Option<&OsStr>) -> bool {
  term.is_some_and(|term| term == "dumb")
}

/// Whether `FORCE_COLOR` forces colour on: any value but `0` (and empty,
/// which is unset).
pub fn is_forced(force_color: Option<&OsStr>) -> bool {
  force_color.is_some_and(|value| !value.is_empty() && value != "0")
}

/// Whether a stream shows colour, given the user's settings (`allowed`,
/// see [`color_after`]): it is a terminal and `TERM` isn't `dumb`, or
/// `FORCE_COLOR` forces it.
pub fn stream_shows_color(
  allowed: bool,
  force_color: Option<&OsStr>,
  is_terminal: bool,
  term: Option<&OsStr>,
) -> bool {
  allowed
    && (is_forced(force_color) || (is_terminal && !is_dumb_terminal(term)))
}

/// What `apply` decided: unset (upstream's rule), then a bit for each
/// stream.
static STREAMS: AtomicU8 = AtomicU8::new(0);
const SET: u8 = 1;
const STDOUT: u8 = 2;
const STDERR: u8 = 4;

/// Whether stdout gets colour, once `apply` has run.
pub fn stdout_color() -> Option<bool> {
  let streams = STREAMS.load(Ordering::Relaxed);
  (streams & SET != 0).then_some(streams & STDOUT != 0)
}

/// Whether stderr gets colour, once `apply` has run.
pub fn stderr_color() -> Option<bool> {
  let streams = STREAMS.load(Ordering::Relaxed);
  (streams & SET != 0).then_some(streams & STDERR != 0)
}

/// Decides colour from the environment, the terminal and `--no-color`
/// (`false` where there are no Ende flags, as in a compiled binary). The
/// first call records what `deno_terminal` made of `NO_COLOR` and
/// `FORCE_COLOR`, so a later call can undo an earlier guess.
pub fn apply(no_color_flag: bool) {
  use std::io::IsTerminal;
  static INITIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
  let initial = *INITIAL.get_or_init(deno_terminal::colors::use_color);
  // These names have no `DENO` spelling to fall back to.
  let (ende_no_color, force_color, term) = (
    std::env::var_os("ENDE_NO_COLOR"),
    std::env::var_os("FORCE_COLOR"),
    std::env::var_os("TERM"),
  );
  let allowed = color_after(
    initial,
    color_is_off(
      no_color_flag,
      ende_no_color.as_deref(),
      force_color.as_deref(),
    ),
  );
  let stdout = stream_shows_color(
    allowed,
    force_color.as_deref(),
    std::io::stdout().is_terminal(),
    term.as_deref(),
  );
  let stderr = stream_shows_color(
    allowed,
    force_color.as_deref(),
    std::io::stderr().is_terminal(),
    term.as_deref(),
  );
  STREAMS.store(
    SET | if stdout { STDOUT } else { 0 } | if stderr { STDERR } else { 0 },
    Ordering::Relaxed,
  );
  deno_terminal::colors::set_use_color(stdout && stderr);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_later_call_undoes_an_earlier_guess() {
    assert!(!color_after(true, true)); // the guess
    assert!(color_after(true, false)); // the truth
    // what NO_COLOR turned off stays off
    assert!(!color_after(false, false));
  }

  #[test]
  fn color_is_off_by_the_flag_or_the_env() {
    let off = |flag, ende_no_color: Option<&str>, force: Option<&str>| {
      color_is_off(flag, ende_no_color.map(OsStr::new), force.map(OsStr::new))
    };
    assert!(!off(false, None, None));
    assert!(off(true, None, None));
    assert!(off(false, Some("1"), None));
    // empty means unset, as for NO_COLOR
    assert!(!off(false, Some(""), None));
    assert!(off(false, None, Some("0")));
    assert!(!off(false, None, Some("1")));
    assert!(!off(false, None, Some("")));
    // the flag wins over FORCE_COLOR
    assert!(off(true, None, Some("1")));
  }

  #[test]
  fn each_stream_follows_its_own_terminal() {
    let shows = |allowed, force: Option<&str>, tty, term: Option<&str>| {
      stream_shows_color(
        allowed,
        force.map(OsStr::new),
        tty,
        term.map(OsStr::new),
      )
    };
    assert!(shows(true, None, true, None));
    assert!(shows(true, None, true, Some("xterm-256color")));
    assert!(!shows(true, None, false, None));
    assert!(!shows(true, None, true, Some("dumb")));
    // FORCE_COLOR forces it, except `0` (and empty, which is unset)
    assert!(shows(true, Some("1"), false, Some("dumb")));
    assert!(!shows(true, Some("0"), false, None));
    assert!(!shows(true, Some(""), false, None));
    // the user's settings win over everything
    assert!(!shows(false, Some("1"), true, None));
  }

  #[test]
  fn only_term_dumb_is_a_dumb_terminal() {
    assert!(is_dumb_terminal(Some(OsStr::new("dumb"))));
    assert!(!is_dumb_terminal(Some(OsStr::new("xterm"))));
    assert!(!is_dumb_terminal(Some(OsStr::new(""))));
    assert!(!is_dumb_terminal(None));
  }
}
