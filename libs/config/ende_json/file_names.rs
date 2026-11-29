// Copyright 2018-2026 the Deno authors. MIT license.

//! Names of the config file and lockfile. The old `deno.*` names are still
//! read as deprecated fallbacks.

use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

use sys_traits::FsMetadata;

/// Config file names recognized during discovery, in priority order. The
/// `deno.*` names are deprecated fallbacks.
pub const CONFIG_FILE_NAMES: [&str; 4] =
  ["ende.json", "ende.jsonc", "deno.json", "deno.jsonc"];

/// The file name used when creating a new config file.
pub const DEFAULT_CONFIG_FILE_NAME: &str = "ende.json";

/// The default lockfile name.
pub const LOCKFILE_NAME: &str = "ende.lock";

/// The deprecated lockfile name, used when it exists and `ende.lock` doesn't.
pub const DEPRECATED_LOCKFILE_NAME: &str = "deno.lock";

/// Whether `name` is one of the [`CONFIG_FILE_NAMES`].
pub fn is_config_file_name(name: &str) -> bool {
  CONFIG_FILE_NAMES.contains(&name)
}

/// Resolves the default lockfile path for a config in `dir`: `ende.lock`, or
/// an existing `deno.lock` when there is no `ende.lock` (with a deprecation
/// warning).
pub fn resolve_default_lockfile_path(
  sys: &impl FsMetadata,
  dir: &Path,
) -> PathBuf {
  let path = dir.join(LOCKFILE_NAME);
  if !sys.fs_exists_no_err(&path) {
    let deprecated_path = dir.join(DEPRECATED_LOCKFILE_NAME);
    if sys.fs_exists_no_err(&deprecated_path) {
      warn_if_deprecated_file_name(&deprecated_path);
      return deprecated_path;
    }
  }
  path
}

/// Prints a deprecation warning if `path` has a deprecated `deno.*` config or
/// lockfile name. Warns at most once per path per process.
pub fn warn_if_deprecated_file_name(path: &Path) {
  let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
    return;
  };
  let replacement = match name {
    "deno.json" => "ende.json",
    "deno.jsonc" => "ende.jsonc",
    "deno.lock" => "ende.lock",
    _ => return,
  };
  static WARNED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
  if WARNED.lock().unwrap().insert(path.to_path_buf()) {
    let dir = path.parent().unwrap_or(path);
    // (Ende only.) The same `Warning` word as the other warnings.
    log::warn!(
      "{} \"{}\" in {} is deprecated. Rename it to \"{}\".",
      deno_terminal::colors::yellow("Warning"),
      name,
      dir.display(),
      replacement
    );
  }
}

/// (Ende only.) The `deno.json(c)` files in `folder` that are ignored
/// because the config that was read, `found`, is an `ende.json(c)` in the
/// same folder.
fn ignored_deprecated_configs(
  sys: &impl FsMetadata,
  folder: &Path,
  found: &str,
) -> Vec<&'static str> {
  if !matches!(found, "ende.json" | "ende.jsonc") {
    return Vec::new();
  }
  ["deno.json", "deno.jsonc"]
    .into_iter()
    .filter(|name| sys.fs_exists_no_err(folder.join(name)))
    .collect()
}

/// (Ende only.) Warns, once per file per process, about a `deno.json(c)`
/// beside `config_path`, a config in use named `ende.json(c)`: it is never
/// read, and nothing else says so. (A `deno.json` that `--config` names is
/// the config in use, so it isn't asked about.)
pub fn warn_if_deprecated_config_is_ignored(
  sys: &impl FsMetadata,
  config_path: &Path,
) {
  let (Some(folder), Some(found)) = (
    config_path.parent(),
    config_path.file_name().and_then(|name| name.to_str()),
  ) else {
    return;
  };
  static WARNED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
  for name in ignored_deprecated_configs(sys, folder, found) {
    let ignored = folder.join(name);
    if WARNED.lock().unwrap().insert(ignored.clone()) {
      log::warn!(
        "{} {} is ignored because {} is in the same folder. Remove it, or move its settings into {}.",
        deno_terminal::colors::yellow("Warning"),
        ignored.display(),
        found,
        found
      );
    }
  }
}

#[cfg(test)]
mod test {
  use sys_traits::impls::InMemorySys;

  use super::*;

  #[test]
  fn default_lockfile_path() {
    let sys = InMemorySys::default();
    let dir = PathBuf::from("/project");
    sys.fs_insert(dir.join("ende.json"), "{}");
    // neither exists
    assert_eq!(
      resolve_default_lockfile_path(&sys, &dir),
      dir.join("ende.lock")
    );
    // only deno.lock exists
    sys.fs_insert(dir.join("deno.lock"), "{}");
    assert_eq!(
      resolve_default_lockfile_path(&sys, &dir),
      dir.join("deno.lock")
    );
    // both exist
    sys.fs_insert(dir.join("ende.lock"), "{}");
    assert_eq!(
      resolve_default_lockfile_path(&sys, &dir),
      dir.join("ende.lock")
    );
  }

  // (Ende only.)
  #[test]
  fn deno_config_beside_ende_config_is_ignored() {
    let sys = InMemorySys::default();
    let dir = PathBuf::from("/project");
    sys.fs_insert(dir.join("ende.json"), "{}");
    assert!(ignored_deprecated_configs(&sys, &dir, "ende.json").is_empty());
    sys.fs_insert(dir.join("deno.json"), "{}");
    sys.fs_insert(dir.join("deno.jsonc"), "{}");
    assert_eq!(
      ignored_deprecated_configs(&sys, &dir, "ende.json"),
      vec!["deno.json", "deno.jsonc"]
    );
    assert_eq!(
      ignored_deprecated_configs(&sys, &dir, "ende.jsonc"),
      vec!["deno.json", "deno.jsonc"]
    );
    // a deno.json that is the config read isn't ignored
    assert!(ignored_deprecated_configs(&sys, &dir, "deno.json").is_empty());
  }
}
