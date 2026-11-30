// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) Where `localStorage` and the Cache API keep each origin's
//! data: `<data dir>/location_data` (see
//! [`ende_cache_dir::resolve_ende_user_dir`]), not the cache folder, so
//! `ende clean` and clearing caches leave it alone. It used to be
//! `<ENDE_DIR>/location_data`, and is moved from there once.
//!
//! An env file can't move the data folder or the cache folder (see
//! `NOT_FROM_ENV_FILES` in cli/util/env.rs), so a project can't point the
//! move at itself or plant data to be moved.

use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use ende_core::anyhow::bail;
use ende_core::error::AnyError;

use crate::cache::EndeDir;
use crate::colors;
use crate::sys::CliSys;

/// The old folder, in the cache folder, and the new one (`None` without a
/// home folder: then the old place is the only one).
fn folders(ende_dir: &EndeDir) -> (PathBuf, Option<PathBuf>) {
  let old = ende_dir.origin_data_folder_path();
  let new = ende_cache_dir::resolve_ende_user_dir(
    &CliSys::default(),
    ende_cache_dir::EndeUserDirKind::Data,
  )
  .map(|dir| dir.join("location_data"))
  .filter(|new| *new != old);
  (old, new)
}

/// Where the data is, or will be once something uses it, without moving
/// anything (for `ende info`).
pub fn origin_data_folder_for_display(ende_dir: &EndeDir) -> PathBuf {
  let (old, new) = folders(ende_dir);
  new.unwrap_or(old)
}

/// The folder to use, after moving the old one there if it's still in the
/// cache folder. When that move fails, the old folder keeps being used (and
/// the move is tried again next time), with a warning at most once a day.
pub fn origin_data_folder(ende_dir: &EndeDir) -> PathBuf {
  static FOLDER: OnceLock<PathBuf> = OnceLock::new();
  FOLDER
    .get_or_init(|| {
      let (old, Some(new)) = folders(ende_dir) else {
        return ende_dir.origin_data_folder_path();
      };
      match move_once(&old, &new) {
        Ok(()) => new,
        Err(err) => {
          if warn_today(&ende_dir.root) {
            log::warn!(
              "{} Could not move the localStorage data from {} to {}: {err}; using {} for now. Move it yourself with: mv \"{}\" \"{}\"",
              colors::yellow("Warning"),
              old.display(),
              new.display(),
              old.display(),
              old.display(),
              new.display(),
            );
          }
          old
        }
      }
    })
    .clone()
}

/// For `ende clean`, before it removes the cache folder: moves the data out
/// of it, and refuses if any stays there (an older Ende may have written it
/// again after the move, or the move failed). Returns where the data is
/// kept, if anywhere.
pub fn origin_data_folder_before_clean(
  ende_dir: &EndeDir,
) -> Result<Option<PathBuf>, AnyError> {
  let (old, new) = folders(ende_dir);
  let Some(new) = new else {
    if old.exists() {
      bail!(
        "{} holds localStorage data and is inside the cache folder, so nothing was removed. Ende has no data folder to move it to (no home folder); move it elsewhere first.",
        old.display()
      );
    }
    return Ok(None);
  };
  let moved = move_once(&old, &new);
  if old.exists() {
    let why = match moved {
      Err(err) => format!("could not be moved to {} ({err})", new.display()),
      // `new` was there already: an older Ende wrote `old` again.
      Ok(()) => format!(
        "is localStorage data an older Ende wrote after it moved to {}, and the two aren't merged",
        new.display()
      ),
    };
    bail!(
      "{} {why}, so nothing was removed. Move it with `mv \"{}\" \"{}\"` if {} doesn't exist yet, or delete it if you don't need it, then run `ende clean` again.",
      old.display(),
      old.display(),
      new.display(),
      new.display(),
    );
  }
  Ok(new.exists().then_some(new))
}

/// True at most once a day per cache folder, so a move that keeps failing
/// doesn't warn on every run.
fn warn_today(cache_root: &Path) -> bool {
  let stamp = cache_root.join(".location_data_move_warned");
  let recent = std::fs::metadata(&stamp)
    .and_then(|m| m.modified())
    .ok()
    .and_then(|time| time.elapsed().ok())
    .is_some_and(|age| age < Duration::from_secs(24 * 60 * 60));
  if recent {
    return false;
  }
  let _ = std::fs::create_dir_all(cache_root);
  let _ = std::fs::write(&stamp, "");
  true
}

/// Creates `dir` readable by its owner only (0700 on Unix), with its
/// parents as usual.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
  if dir.exists() {
    return Ok(());
  }
  if let Some(parent) = dir.parent() {
    std::fs::create_dir_all(parent)?;
  }
  #[cfg(unix)]
  let builder = {
    let mut builder = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
  };
  #[cfg(not(unix))]
  let builder = std::fs::DirBuilder::new();
  match builder.create(dir) {
    Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => Err(err),
    _ => Ok(()),
  }
}

/// Moves `old` to `new`, unless `new` exists already or there's no `old`.
/// `new`'s parent (`<data>/ende`) is created private if it's new. Several
/// processes may run this at once: a rename either happens whole or not at
/// all, and whoever loses finds `new` in place. Nothing is deleted unless
/// the data is in `new` first.
fn move_once(old: &Path, new: &Path) -> std::io::Result<()> {
  if new.exists() || !old.exists() {
    return Ok(());
  }
  // (Created private here, or by the storage itself when it's first used:
  // see `create_private_dir_all` in ext/webstorage and ext/cache.)
  if let Some(parent) = new.parent() {
    create_private_dir(parent)?;
  }
  match std::fs::rename(old, new) {
    Ok(()) => {
      make_private(new);
      Ok(())
    }
    // Another process moved it first.
    Err(_) if new.exists() => Ok(()),
    Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
      copy_into_place(old, new)
    }
    Err(err) => Err(err),
  }
}

/// A renamed folder keeps its old mode (often 0755): after a move, the
/// folder and its parent (`<data>/ende`) are made private (0700 on Unix).
fn make_private(new: &Path) {
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    for dir in [Some(new), new.parent()].into_iter().flatten() {
      let _ =
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
  }
  #[cfg(not(unix))]
  let _ = new;
}

const MOVING_PREFIX: &str = ".location_data.";
const MOVING_SUFFIX: &str = ".moving";

/// Across file systems: copies `old` into a new folder of its own beside
/// `new` (a random name, private), renames that into place, then removes
/// `old`. Only this process's own folder is ever removed on failure. Copies
/// that crashed processes left behind are removed when they're over an hour
/// old and `old` still exists, so the data is still safe there.
fn copy_into_place(old: &Path, new: &Path) -> std::io::Result<()> {
  let parent = new.parent().unwrap_or(Path::new("."));
  remove_stale_copies(parent, Duration::from_secs(60 * 60));
  let temp = tempfile::Builder::new()
    .prefix(MOVING_PREFIX)
    .suffix(MOVING_SUFFIX)
    .tempdir_in(parent)?;
  if let Err(err) = crate::tools::compile::copy_dir_all(old, temp.path()) {
    // Another process moved it first (and removed `old` mid-copy).
    if new.exists() {
      return Ok(());
    }
    return Err(std::io::Error::other(err.to_string()));
  }
  match std::fs::rename(temp.path(), new) {
    Ok(()) => {
      make_private(new);
      let _ = std::fs::remove_dir_all(old);
      Ok(())
    }
    // Another process copied it first; `temp` is removed when dropped.
    Err(_) if new.exists() => Ok(()),
    Err(err) => Err(err),
  }
}

fn remove_stale_copies(parent: &Path, max_age: Duration) {
  let Ok(entries) = std::fs::read_dir(parent) else {
    return;
  };
  for entry in entries.flatten() {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    if !name.starts_with(MOVING_PREFIX) || !name.ends_with(MOVING_SUFFIX) {
      continue;
    }
    let old_enough = entry
      .metadata()
      .and_then(|m| m.modified())
      .ok()
      .and_then(|time| time.elapsed().ok())
      .is_some_and(|age| age > max_age);
    if old_enough {
      let _ = std::fs::remove_dir_all(entry.path());
    }
  }
}

#[cfg(test)]
mod tests {
  use super::copy_into_place;
  use super::move_once;
  use super::remove_stale_copies;

  fn write(path: &std::path::Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
  }

  #[test]
  fn moves_once_and_keeps_the_new_folder() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("cache").join("location_data");
    let new = dir.path().join("data").join("ende").join("location_data");
    write(&old.join("abc").join("local_storage"), "old");

    move_once(&old, &new).unwrap();
    assert!(!old.exists());
    assert_eq!(
      std::fs::read_to_string(new.join("abc").join("local_storage")).unwrap(),
      "old"
    );

    // Idempotent: a later old folder (an older Ende wrote one) is left
    // alone, and the new one is kept.
    write(&old.join("abc").join("local_storage"), "older");
    move_once(&old, &new).unwrap();
    assert_eq!(
      std::fs::read_to_string(old.join("abc").join("local_storage")).unwrap(),
      "older"
    );
    assert_eq!(
      std::fs::read_to_string(new.join("abc").join("local_storage")).unwrap(),
      "old"
    );
  }

  #[test]
  fn nothing_to_move() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("cache").join("location_data");
    let new = dir.path().join("data").join("location_data");
    move_once(&old, &new).unwrap();
    assert!(!new.exists());
  }

  #[test]
  fn several_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("cache").join("location_data");
    let new = dir.path().join("data").join("ende").join("location_data");
    for i in 0..20 {
      write(&old.join(format!("origin{i}")).join("local_storage"), "x");
    }
    let threads = (0..8)
      .map(|_| {
        let (old, new) = (old.clone(), new.clone());
        std::thread::spawn(move || move_once(&old, &new))
      })
      .collect::<Vec<_>>();
    for thread in threads {
      thread.join().unwrap().unwrap();
    }
    for i in 0..20 {
      assert!(
        new
          .join(format!("origin{i}"))
          .join("local_storage")
          .exists()
      );
    }
  }

  // Failure leaves the old data where it was.
  #[cfg(unix)]
  #[test]
  fn failure_keeps_the_old_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("cache").join("location_data");
    let data = dir.path().join("data");
    write(&old.join("abc").join("local_storage"), "old");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500))
      .unwrap();
    let result = move_once(&old, &data.join("ende").join("location_data"));
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))
      .unwrap();
    assert!(result.is_err());
    assert_eq!(
      std::fs::read_to_string(old.join("abc").join("local_storage")).unwrap(),
      "old"
    );
  }

  // Across file systems: a private copy of its own, renamed into place.
  #[test]
  fn copies_into_place() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("cache").join("location_data");
    let new = dir.path().join("data").join("ende").join("location_data");
    write(&old.join("abc").join("local_storage"), "old");
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    // Another process's copy, in progress: left alone.
    let theirs = new.parent().unwrap().join(".location_data.xyz.moving");
    write(&theirs.join("partial"), "x");
    copy_into_place(&old, &new).unwrap();
    assert!(!old.exists());
    assert_eq!(
      std::fs::read_to_string(new.join("abc").join("local_storage")).unwrap(),
      "old"
    );
    assert!(theirs.join("partial").exists());
    // No copy of this process's is left.
    let leftovers = std::fs::read_dir(new.parent().unwrap())
      .unwrap()
      .flatten()
      .filter(|e| e.path() != theirs && e.path() != new)
      .count();
    assert_eq!(leftovers, 0);
    // Old enough, it's a crashed process's copy, and goes.
    remove_stale_copies(new.parent().unwrap(), std::time::Duration::ZERO);
    assert!(!theirs.exists());
  }

  #[cfg(unix)]
  #[test]
  fn the_ende_data_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("cache").join("location_data");
    let new = dir.path().join("data").join("ende").join("location_data");
    write(&old.join("abc").join("local_storage"), "old");
    // A folder that was 0755 where it was.
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755))
      .unwrap();
    move_once(&old, &new).unwrap();
    for dir in [new.parent().unwrap(), new.as_path()] {
      let mode = std::fs::metadata(dir).unwrap().permissions().mode();
      assert_eq!(mode & 0o777, 0o700, "{}", dir.display());
    }
  }
}
