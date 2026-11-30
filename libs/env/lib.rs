// Copyright 2018-2026 the Deno authors. MIT license.

//! Reads Ende environment variables (`ENDE_*`, and names with an `ENDE`
//! segment such as `OTEL_ENDE_*`). When the variable is not set, the
//! deprecated name with `DENO` in place of `ENDE` (`DENO_X`, `OTEL_DENO_X`) is
//! read instead and a deprecation warning is printed to stderr (once per
//! variable per process).
//!
//! (Ende only.) Names of folders never fall back (see [`FOLDER_NAMES`]), and
//! `--quiet` hides these warnings (see [`set_quiet`]).

use std::collections::BTreeSet;
use std::env::VarError;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use sys_traits::EnvVar;

/// (Ende only.) Names of folders. `DENO_DIR` and its like belong to the real
/// Deno, which is often installed beside Ende, so Ende never reads them: a
/// stray `DENO_DIR` must not move Ende's cache into Deno's.
///
/// These are the places Ende writes to (read-only ones such as `ENDE_CERT`
/// keep falling back).
const FOLDER_NAMES: [&str; 5] = [
  "ENDE_DIR",
  "ENDE_INSTALL_ROOT",
  "ENDE_COVERAGE_DIR",
  "ENDE_REPL_HISTORY",
  "ENDE_AUDIT_PERMISSIONS",
];

/// (Ende only.) What setting the Ende name of a folder variable does, for
/// the note.
fn folder_purpose(name: &str) -> &'static str {
  match name {
    "ENDE_DIR" => "move Ende's cache",
    "ENDE_INSTALL_ROOT" => "move where `ende install -g` puts executables",
    "ENDE_COVERAGE_DIR" => "choose where coverage is written",
    "ENDE_REPL_HISTORY" => "choose the REPL history file",
    "ENDE_AUDIT_PERMISSIONS" => "write a permission audit",
    _ => "set it",
  }
}

/// (Ende only.) Set when the run is `--quiet` (or its log level hides
/// warnings), so the warnings here stay silent.
static QUIET: AtomicBool = AtomicBool::new(false);

/// (Ende only.) Silences (or restores) the warnings about `DENO` names. The
/// log level is only known once the flags are parsed, so this is called
/// then.
pub fn set_quiet(quiet: bool) {
  QUIET.store(quiet, Ordering::Relaxed);
}

fn warning_is_shown() -> bool {
  !QUIET.load(Ordering::Relaxed)
}

/// (Ende only.) Prints `message` to stderr unless quiet.
fn warn(message: &str) {
  if warning_is_shown() {
    #[allow(
      clippy::print_stderr,
      reason = "env vars can be read before any logger is initialized"
    )]
    {
      eprintln!("{message}");
    }
  }
}

/// (Ende only.) The note for a `DENO` folder name that is set while its
/// Ende name isn't (`ende_is_set`); `None` when the user set the Ende name,
/// since they know.
fn folder_note(
  deprecated_name: &str,
  name: &str,
  ende_is_set: bool,
) -> Option<String> {
  (!ende_is_set).then(|| {
    format!(
      "{} {deprecated_name} is set, but Ende doesn't read it. Set {name} to {}.",
      deno_terminal::colors::yellow("Warning"),
      folder_purpose(name)
    )
  })
}

/// Reads `name` (an Ende name, see the module docs) from `sys`, falling back
/// to the deprecated `DENO` name.
pub fn env_var_os(sys: &impl EnvVar, name: &str) -> Option<OsString> {
  read(name, |key| sys.env_var_os(key))
}

/// Like [`env_var_os`], but returns the value as a `String`.
pub fn env_var(sys: &impl EnvVar, name: &str) -> Result<String, VarError> {
  into_string(env_var_os(sys, name))
}

/// Like [`env_var_os`], but returns a path and treats an empty value as
/// unset.
pub fn env_var_path(sys: &impl EnvVar, name: &str) -> Option<PathBuf> {
  env_var_os(sys, name)
    .filter(|value| !value.is_empty())
    .map(PathBuf::from)
}

/// Reads `name` (an Ende name, see the module docs) from the process
/// environment, falling back to the deprecated `DENO` name.
pub fn var_os(name: &str) -> Option<OsString> {
  #[allow(
    clippy::disallowed_methods,
    reason = "this crate exists to read the process environment"
  )]
  read(name, |key| std::env::var_os(key))
}

/// Like [`var_os`], but returns the value as a `String`.
pub fn var(name: &str) -> Result<String, VarError> {
  into_string(var_os(name))
}

/// Like [`var`], but reads each name through `get`, e.g. a view of the
/// environment that has variables the process environment doesn't.
pub fn var_with(
  name: &str,
  get: impl Fn(&str) -> Option<OsString>,
) -> Result<String, VarError> {
  into_string(read(name, get))
}

/// (Ende only.) Prefixes of names Ende reads under the `ENDE_` name only,
/// without this crate: `ENDE_ALLOW_*`, a compiled binary's narrowing
/// (`Permissions::narrow_from_env`). Their `DENO_` spellings mean nothing.
const ENDE_ONLY_PREFIXES: [&str; 1] = ["ENDE_ALLOW_"];

/// (Ende only.) Whether two environment variable names are the same name:
/// in any case when `ignore_case`, as on Windows (pass `cfg!(windows)`).
pub fn same_name(a: &str, b: &str, ignore_case: bool) -> bool {
  if ignore_case {
    a.eq_ignore_ascii_case(b)
  } else {
    a == b
  }
}

/// (Ende only.) Whether `is_set` says `name` is set, or the other spelling
/// Ende reads for it: `DENO_X` for `ENDE_X` and back, when `ENDE_X` is read
/// with the `DENO_` fallback (not a folder name, see [`FOLDER_NAMES`], nor
/// [`ENDE_ONLY_PREFIXES`]). An env file can't set a name then: Ende reads
/// `ENDE_X` before `DENO_X`, so a project's `ENDE_X` would be read over the
/// user's `DENO_X`. Names are compared by [`same_name`] with `ignore_case`,
/// and `is_set` must compare them the same way.
pub fn either_spelling_is_set(
  name: &str,
  ignore_case: bool,
  is_set: impl Fn(&str) -> bool,
) -> bool {
  if is_set(name) {
    return true;
  }
  let has_prefix = |name: &str, prefix: &str| {
    name
      .get(..prefix.len())
      .is_some_and(|head| same_name(head, prefix, ignore_case))
  };
  let Some(own_prefix) =
    ["ENDE_", "DENO_"].into_iter().find(|p| has_prefix(name, p))
  else {
    return false;
  };
  let rest = &name[own_prefix.len()..];
  let ende_name = format!("ENDE_{rest}");
  let falls_back = !FOLDER_NAMES
    .iter()
    .any(|folder| same_name(folder, &ende_name, ignore_case))
    && !ENDE_ONLY_PREFIXES
      .iter()
      .any(|prefix| has_prefix(&ende_name, prefix));
  if !falls_back {
    return false;
  }
  if own_prefix == "ENDE_" {
    is_set(&format!("DENO_{rest}"))
  } else {
    is_set(&ende_name)
  }
}

fn read(
  name: &str,
  get: impl Fn(&str) -> Option<OsString>,
) -> Option<OsString> {
  let Some(deprecated_name) = deprecated_name(name) else {
    debug_assert!(false, "expected a name with an ENDE segment, got {name}");
    return get(name);
  };
  let ende_value = get(name);
  if FOLDER_NAMES.contains(&name) {
    // (Ende only.) Never falls back; a one-time note says so.
    if get(&deprecated_name).is_some()
      && first_use_of_deprecated_name(&deprecated_name)
      && let Some(note) =
        folder_note(&deprecated_name, name, ende_value.is_some())
    {
      warn(&note);
    }
    return ende_value;
  }
  if let Some(value) = ende_value {
    return Some(value);
  }
  let value = get(&deprecated_name)?;
  if first_use_of_deprecated_name(&deprecated_name) {
    warn(&format!(
      "{} {deprecated_name} is deprecated. Use {name} instead.",
      deno_terminal::colors::yellow("Warning")
    ));
  }
  Some(value)
}

/// The deprecated name for `name`: its first `ENDE` segment (between `_`s)
/// replaced with `DENO`, e.g. `OTEL_ENDE_CONSOLE` -> `OTEL_DENO_CONSOLE`.
fn deprecated_name(name: &str) -> Option<String> {
  let mut segments = name.split('_').collect::<Vec<_>>();
  let index = segments.iter().position(|segment| *segment == "ENDE")?;
  segments[index] = "DENO";
  Some(segments.join("_"))
}

/// Returns `true` only the first time it's called for `deprecated_name`.
fn first_use_of_deprecated_name(deprecated_name: &str) -> bool {
  static WARNED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
  WARNED.lock().unwrap().insert(deprecated_name.to_string())
}

fn into_string(value: Option<OsString>) -> Result<String, VarError> {
  match value {
    Some(value) => value.into_string().map_err(VarError::NotUnicode),
    None => Err(VarError::NotPresent),
  }
}

#[cfg(test)]
mod test {
  use sys_traits::EnvSetVar;
  use sys_traits::impls::InMemorySys;

  use super::*;

  #[test]
  fn reads_ende_name() {
    let sys = InMemorySys::default();
    sys.env_set_var("ENDE_TEST_ONLY_NEW", "new");
    assert_eq!(env_var(&sys, "ENDE_TEST_ONLY_NEW").unwrap(), "new");
  }

  #[test]
  fn falls_back_to_deno_name() {
    let sys = InMemorySys::default();
    sys.env_set_var("DENO_TEST_ONLY_OLD", "old");
    assert_eq!(env_var(&sys, "ENDE_TEST_ONLY_OLD").unwrap(), "old");
  }

  #[test]
  fn ende_name_wins_over_deno_name() {
    let sys = InMemorySys::default();
    sys.env_set_var("ENDE_TEST_BOTH", "new");
    sys.env_set_var("DENO_TEST_BOTH", "old");
    assert_eq!(env_var(&sys, "ENDE_TEST_BOTH").unwrap(), "new");
  }

  #[test]
  fn unset_is_not_present() {
    let sys = InMemorySys::default();
    assert_eq!(env_var(&sys, "ENDE_TEST_UNSET"), Err(VarError::NotPresent));
    assert_eq!(env_var_path(&sys, "ENDE_TEST_UNSET"), None);
  }

  #[test]
  fn empty_path_is_unset() {
    let sys = InMemorySys::default();
    sys.env_set_var("ENDE_TEST_EMPTY_PATH", "");
    assert_eq!(env_var_path(&sys, "ENDE_TEST_EMPTY_PATH"), None);
  }

  #[test]
  fn falls_back_for_names_with_an_ende_segment() {
    let sys = InMemorySys::default();
    sys.env_set_var("OTEL_DENO", "true");
    sys.env_set_var("OTEL_DENO_TEST_ONLY_CONSOLE", "capture");
    sys.env_set_var("X_DENO_TEST_ONLY_TOKEN", "token");
    sys.env_set_var("NO_DENO_TEST_ONLY_HACK", "1");
    assert_eq!(env_var(&sys, "OTEL_ENDE").unwrap(), "true");
    assert_eq!(
      env_var(&sys, "OTEL_ENDE_TEST_ONLY_CONSOLE").unwrap(),
      "capture"
    );
    assert_eq!(env_var(&sys, "X_ENDE_TEST_ONLY_TOKEN").unwrap(), "token");
    assert_eq!(env_var(&sys, "NO_ENDE_TEST_ONLY_HACK").unwrap(), "1");
  }

  #[test]
  fn ende_segment_name_wins_over_deno_segment_name() {
    let sys = InMemorySys::default();
    sys.env_set_var("OTEL_ENDE_TEST_BOTH", "new");
    sys.env_set_var("OTEL_DENO_TEST_BOTH", "old");
    assert_eq!(env_var(&sys, "OTEL_ENDE_TEST_BOTH").unwrap(), "new");
  }

  #[test]
  fn var_with_reads_through_the_getter() {
    let get = |key: &str| {
      (key == "DENO_TEST_ONLY_GETTER").then(|| OsString::from("old"))
    };
    assert_eq!(var_with("ENDE_TEST_ONLY_GETTER", get).unwrap(), "old");
    assert_eq!(
      var_with("ENDE_TEST_ONLY_GETTER_UNSET", get),
      Err(VarError::NotPresent)
    );
  }

  // (Ende only.)
  #[test]
  fn folder_names_never_fall_back() {
    let sys = InMemorySys::default();
    for name in FOLDER_NAMES {
      sys.env_set_var(deprecated_name(name).unwrap(), "/deno/place");
      assert_eq!(env_var_os(&sys, name), None, "{name}");
    }
    assert_eq!(env_var_path(&sys, "ENDE_DIR"), None);
  }

  // (Ende only.) Places Ende writes to never fall back; places it only
  // reads keep falling back.
  #[test]
  fn the_places_ende_writes_to_are_folder_names() {
    for name in [
      "ENDE_DIR",
      "ENDE_INSTALL_ROOT",
      "ENDE_COVERAGE_DIR",
      "ENDE_REPL_HISTORY",
      "ENDE_AUDIT_PERMISSIONS",
    ] {
      assert!(FOLDER_NAMES.contains(&name), "{name}");
    }
    for name in ["ENDE_CERT", "ENDE_PERMISSION_BROKER_PATH"] {
      assert!(!FOLDER_NAMES.contains(&name), "{name}");
    }
  }

  // (Ende only.)
  #[test]
  fn folder_names_are_still_read_under_the_ende_name() {
    let sys = InMemorySys::default();
    sys.env_set_var("ENDE_DIR", "/ende/cache");
    sys.env_set_var("DENO_DIR", "/deno/cache");
    assert_eq!(
      env_var_path(&sys, "ENDE_DIR"),
      Some(PathBuf::from("/ende/cache"))
    );
  }

  // (Ende only.) The note is for someone who exports DENO_DIR for Deno, so it
  // says what Ende does instead, per variable.
  #[test]
  fn the_folder_note_says_what_to_set() {
    deno_terminal::colors::set_use_color(false);
    assert_eq!(
      folder_note("DENO_DIR", "ENDE_DIR", false).as_deref(),
      Some(
        "Warning DENO_DIR is set, but Ende doesn't read it. Set ENDE_DIR to move Ende's cache."
      )
    );
    assert_eq!(
      folder_note("DENO_INSTALL_ROOT", "ENDE_INSTALL_ROOT", false).as_deref(),
      Some(
        "Warning DENO_INSTALL_ROOT is set, but Ende doesn't read it. Set ENDE_INSTALL_ROOT to move where `ende install -g` puts executables."
      )
    );
    // The user set the Ende name, so they know.
    assert_eq!(folder_note("DENO_DIR", "ENDE_DIR", true), None);
  }

  #[test]
  fn deprecated_names() {
    assert_eq!(deprecated_name("ENDE_DIR").as_deref(), Some("DENO_DIR"));
    assert_eq!(deprecated_name("OTEL_ENDE").as_deref(), Some("OTEL_DENO"));
    assert_eq!(
      deprecated_name("OTEL_ENDE_VSOCK").as_deref(),
      Some("OTEL_DENO_VSOCK")
    );
    assert_eq!(deprecated_name("X_ENDE_Y").as_deref(), Some("X_DENO_Y"));
    // Only a whole `ENDE` segment is replaced.
    assert_eq!(deprecated_name("OTEL_EXPORTER_ENDPOINT"), None);
    assert_eq!(deprecated_name("LEGENDE_X"), None);
  }

  // (Ende only.)
  #[test]
  fn either_spelling() {
    for ignore_case in [false, true] {
      let set = |names: &'static [&'static str]| {
        move |name: &str| {
          names.iter().any(|set| same_name(set, name, ignore_case))
        }
      };
      let either = |name: &str, names: &'static [&'static str]| {
        either_spelling_is_set(name, ignore_case, set(names))
      };
      assert!(either("ENDE_X", &["DENO_X"]));
      assert!(either("DENO_X", &["ENDE_X"]));
      assert!(either("PLAIN", &["PLAIN"]));
      assert!(!either("ENDE_Y", &["DENO_X"]));
      assert!(!either("OTHER", &["PLAIN"]));
      // Only the `ENDE_` and `DENO_` prefixes have two spellings.
      assert!(!either("ENDERT_X", &["DENORT_X"]));
      assert!(!either("X_ENDE", &["X_DENO"]));
      // Names read without the fallback have one spelling.
      assert!(!either("ENDE_ALLOW_READ", &["DENO_ALLOW_READ"]));
      assert!(!either("DENO_ALLOW_READ", &["ENDE_ALLOW_READ"]));
      assert!(!either("ENDE_DIR", &["DENO_DIR"]));
      assert!(either("ENDE_ALLOW_READ", &["ENDE_ALLOW_READ"]));
      // Any case only when ignoring case, as on Windows.
      assert_eq!(either("ende_x", &["DENO_X"]), ignore_case);
      assert_eq!(either("deno_x", &["ENDE_X"]), ignore_case);
      assert_eq!(either("plain", &["PLAIN"]), ignore_case);
      assert!(!either("ende_allow_read", &["DENO_ALLOW_READ"]));
    }
  }

  // (Ende only.)
  #[test]
  fn same_names() {
    assert!(same_name("A_B", "A_B", false));
    assert!(!same_name("a_b", "A_B", false));
    assert!(same_name("a_b", "A_B", true));
    assert!(!same_name("A_C", "A_B", true));
  }

  #[test]
  fn warns_once_per_name() {
    assert!(first_use_of_deprecated_name("DENO_TEST_WARN_ONCE_A"));
    assert!(!first_use_of_deprecated_name("DENO_TEST_WARN_ONCE_A"));
    assert!(first_use_of_deprecated_name("DENO_TEST_WARN_ONCE_B"));
  }
}
