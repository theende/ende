// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) Opening a path a permission check resolved, so that the open
//! reaches the file the check matched rules against.
//!
//! `check_open` resolves symlinks and matches deny rules against the real
//! path; the op then opens that path. Between the two, a folder on the path
//! can be swapped for a symlink (or renamed), which used to send the open to
//! a file the check never saw. Here the open refuses symlinks anywhere on
//! the path, and the opened file is then asked where it really is: if that
//! isn't the checked path, the op gets [`FsError::Moved`] and checks the new
//! place before trying there (see `ops.rs`).
//!
//! Without `openat2` (Linux before 5.6, or a sandbox that blocks it) the
//! open falls back to `O_NOFOLLOW`, which guards only the final component;
//! the check of where the file landed (via `/proc/self/fd`) still catches a
//! folder swapped for a symlink. Where `/proc` isn't mounted either, that
//! check can't be made and the file is used as opened, as before.

#![allow(clippy::disallowed_methods, reason = "file system implementation")]

use std::borrow::Cow;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use ende_io::fs::FsError;
use ende_io::fs::FsResult;
use ende_permissions::CheckedPath;
use ende_permissions::CheckedPathBuf;
use ende_permissions::OpenAccessKind;
use ende_permissions::PermissionCheckError;
use ende_permissions::PermissionsContainer;

use crate::OpenOptions;

/// Where an opened file turned out to be, against the path checked for it.
#[derive(Debug, PartialEq, Eq)]
pub enum Landed {
  Same,
  /// Somewhere else: the real path, to check before using the file.
  Moved(PathBuf),
}

/// Where `file`, opened by the checked path `checked`, really is. Fails
/// (closed) where the OS can't say, and with `NotFound` for a file deleted
/// since it was opened (Linux).
pub fn landed(file: &fs::File, checked: &Path) -> io::Result<Landed> {
  landed_at(checked, crate::root::real_path_of_file(file))
}

fn landed_at(checked: &Path, real: io::Result<PathBuf>) -> io::Result<Landed> {
  let real = real?;
  Ok(if real == checked {
    Landed::Same
  } else {
    Landed::Moved(real)
  })
}

/// Whether an open of `path` with `options` is verified. Only for a path
/// `check_open` resolved (never under `-A`, which skips resolving), and for
/// now only read-only opens (writes and creates come in a later stage).
/// `/dev` stays unverified, as before: its pipes (`/dev/fd/N`,
/// `/dev/stdin`) have no path to ask the file for. That leaves the
/// writable folders there (`/dev/shm`, `/dev/mqueue` on Linux) unverified
/// too; on Linux `check_open` doesn't resolve `/dev` paths anyway.
pub(crate) fn applies(path: &CheckedPath, options: &OpenOptions) -> bool {
  let read_only = options.read
    && !options.write
    && !options.append
    && !options.create
    && !options.create_new
    && !options.truncate;
  cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android",
    windows
  )) && read_only
    && path.canonicalized()
    && !(cfg!(unix) && path.starts_with("/dev"))
}

/// Opens the checked path `path`, refusing a symlink anywhere on it, and
/// fails with [`FsError::Moved`] if the file opened isn't at `path`.
pub(crate) fn open_verified(
  options: OpenOptions,
  path: &CheckedPath,
) -> FsResult<fs::File> {
  // Windows has no flag to refuse symlinks on the way: they're followed,
  // and `landed` catches where they lead.
  #[cfg(unix)]
  let file = open_no_symlinks(path, options)?;
  #[cfg(not(unix))]
  let file = crate::std_fs::open_path_with_options(options, path)?;
  match landed(&file, path) {
    Ok(Landed::Same) => Ok(file),
    Ok(Landed::Moved(real)) => Err(FsError::Moved(real)),
    // No /proc: nothing to ask where the file is. Used as opened (see the
    // module docs).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Err(_) if !proc_fd_available() => Ok(file),
    Err(err) => Err(err.into()),
  }
}

/// Checks `real`, where an open of the checked path `checked` landed
/// instead (see [`FsError::Moved`]), for a second attempt there. A denial
/// names the path as asked for, not where it led.
pub fn recheck_moved(
  permissions: &PermissionsContainer,
  real: PathBuf,
  checked: &CheckedPath,
  access_kind: OpenAccessKind,
  api_name: &str,
) -> Result<CheckedPathBuf, PermissionCheckError> {
  permissions
    .check_open_blind(
      Cow::Owned(real),
      access_kind,
      &checked.display().to_string(),
      Some(api_name),
    )
    .map(CheckedPath::into_owned)
}

/// Runs `attempt` on `checked`; if it reports [`FsError::Moved`], checks
/// where the path led and runs it once more there. A second move is
/// returned as is (the op reports the path changed while being opened).
pub fn retry_moved<T>(
  permissions: &PermissionsContainer,
  checked: &CheckedPath,
  access_kind: OpenAccessKind,
  api_name: &str,
  mut attempt: impl FnMut(&CheckedPath) -> FsResult<T>,
) -> Result<FsResult<T>, PermissionCheckError> {
  match attempt(checked) {
    Err(FsError::Moved(real)) => {
      let real =
        recheck_moved(permissions, real, checked, access_kind, api_name)?;
      Ok(attempt(&real.as_checked_path()))
    }
    result => Ok(result),
  }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn proc_fd_available() -> bool {
  static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
  *AVAILABLE.get_or_init(|| Path::new("/proc/self/fd").is_dir())
}

/// Opens `path` without following a symlink anywhere on it: a symlink fails
/// the open as `NotFound`, as a dangling final symlink did before (a
/// resolved path has none, so one is a swap since the check).
#[cfg(unix)]
pub fn open_no_symlinks(
  path: &Path,
  options: OpenOptions,
) -> io::Result<fs::File> {
  open_no_symlinks_unix(path, options).map_err(|err| {
    if err.raw_os_error() == Some(libc::ELOOP) {
      io::Error::from_raw_os_error(libc::ENOENT)
    } else {
      err
    }
  })
}

/// `O_NOFOLLOW_ANY` (macOS 11+): no symlink in any component.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn open_no_symlinks_unix(
  path: &Path,
  mut options: OpenOptions,
) -> io::Result<fs::File> {
  options.custom_flags =
    Some(options.custom_flags.unwrap_or(0) | libc::O_NOFOLLOW_ANY);
  crate::std_fs::open_options(options).open(path)
}

/// `openat2(RESOLVE_NO_SYMLINKS)` (Linux 5.6+); `O_NOFOLLOW` where that
/// isn't available.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_no_symlinks_unix(
  path: &Path,
  options: OpenOptions,
) -> io::Result<fs::File> {
  use rustix::fs::Mode;
  use rustix::fs::OFlags;
  use rustix::fs::ResolveFlags;

  let mut flags = match (options.read, options.write || options.append) {
    (true, true) => OFlags::RDWR,
    (false, true) => OFlags::WRONLY,
    _ => OFlags::RDONLY,
  };
  flags |= OFlags::CLOEXEC;
  if options.append {
    flags |= OFlags::APPEND;
  }
  if options.create_new {
    flags |= OFlags::CREATE | OFlags::EXCL;
  } else if options.create {
    flags |= OFlags::CREATE;
  }
  if options.truncate && !options.create_new {
    flags |= OFlags::TRUNC;
  }
  if let Some(custom) = options.custom_flags {
    flags |= OFlags::from_bits_retain(custom as _);
  }
  // openat2 refuses a mode without O_CREAT.
  let mode = if flags.contains(OFlags::CREATE) {
    Mode::from_bits_truncate(options.mode.unwrap_or(0o666) & 0o777)
  } else {
    Mode::empty()
  };
  if !openat2_available() {
    let mut options = options;
    options.custom_flags =
      Some(options.custom_flags.unwrap_or(0) | libc::O_NOFOLLOW);
    return crate::std_fs::open_options(options).open(path);
  }
  // A checked path is absolute: ABS refuses anything else.
  let fd = rustix::fs::openat2(
    rustix::fs::ABS,
    path,
    flags,
    mode,
    ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS,
  )?;
  Ok(fs::File::from(fd))
}

/// Whether `openat2` works here: not before Linux 5.6, nor where a seccomp
/// filter refuses it (ENOSYS or EPERM). Asked once.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn openat2_available() -> bool {
  use rustix::fs::Mode;
  use rustix::fs::OFlags;
  use rustix::fs::ResolveFlags;

  static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
  *AVAILABLE.get_or_init(|| {
    rustix::fs::openat2(
      rustix::fs::ABS,
      "/",
      OFlags::PATH | OFlags::CLOEXEC,
      Mode::empty(),
      ResolveFlags::NO_SYMLINKS,
    )
    .is_ok()
  })
}

/// Other Unix: `O_NOFOLLOW` only (not verified; see [`applies`]).
#[cfg(all(
  unix,
  not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
  ))
))]
fn open_no_symlinks_unix(
  path: &Path,
  mut options: OpenOptions,
) -> io::Result<fs::File> {
  options.custom_flags =
    Some(options.custom_flags.unwrap_or(0) | libc::O_NOFOLLOW);
  crate::std_fs::open_options(options).open(path)
}

#[cfg(test)]
#[allow(
  clippy::disallowed_types,
  reason = "PermissionsContainer takes a std Arc"
)]
mod tests {
  use std::borrow::Cow;
  use std::io::Read;
  use std::sync::Arc;

  use ende_permissions::OpenAccessKind;
  use ende_permissions::Permissions;
  use ende_permissions::PermissionsContainer;
  use ende_permissions::PermissionsOptions;
  use ende_permissions::RuntimePermissionDescriptorParser;

  use super::*;

  /// `d/x/a/f` holds "public", `d/secret/f` holds "SECRET", and
  /// `d/hold_link/a` links to `../secret`, ready to be swapped in for
  /// `d/x` (as in the check_open_race spec).
  struct Tree {
    _tmp: tempfile::TempDir,
    d: PathBuf,
  }

  fn tree() -> Tree {
    let tmp = tempfile::TempDir::new().unwrap();
    let d =
      deno_path_util::strip_unc_prefix(fs::canonicalize(tmp.path()).unwrap())
        .join("d");
    fs::create_dir_all(d.join("secret")).unwrap();
    fs::create_dir_all(d.join("x/a")).unwrap();
    fs::create_dir_all(d.join("hold_link")).unwrap();
    fs::write(d.join("secret/f"), "SECRET").unwrap();
    fs::write(d.join("x/a/f"), "public").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../secret", d.join("hold_link/a")).unwrap();
    #[cfg(windows)]
    junction::create(d.join("secret"), d.join("hold_link/a")).unwrap();
    Tree { _tmp: tmp, d }
  }

  impl Tree {
    /// Swaps `d/x` for the folder whose `a` links into `d/secret`.
    fn swap_in_link(&self) {
      fs::rename(self.d.join("x"), self.d.join("hold_real")).unwrap();
      fs::rename(self.d.join("hold_link"), self.d.join("x")).unwrap();
    }

    fn permissions(&self) -> PermissionsContainer {
      let parser =
        RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_read: Some(vec![self.d.to_string_lossy().into_owned()]),
          deny_read: Some(vec![
            self.d.join("secret").to_string_lossy().into_owned(),
          ]),
          ..Default::default()
        },
      )
      .unwrap();
      PermissionsContainer::new(Arc::new(parser), perms)
    }
  }

  fn read_to_string(mut file: fs::File) -> String {
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
  }

  #[test]
  fn landed_at_the_checked_path_is_same() {
    let checked = Path::new("/a/b");
    assert_eq!(
      landed_at(checked, Ok(PathBuf::from("/a/b"))).unwrap(),
      Landed::Same
    );
  }

  #[test]
  fn landed_elsewhere_is_moved() {
    let checked = Path::new("/a/b");
    assert_eq!(
      landed_at(checked, Ok(PathBuf::from("/secret/b"))).unwrap(),
      Landed::Moved(PathBuf::from("/secret/b"))
    );
  }

  /// Where the OS can't say (no /proc on Linux, say), `landed` fails rather
  /// than guessing; a deleted file's `NotFound` passes through.
  #[test]
  fn landed_fails_closed_when_the_real_path_is_unknown() {
    let checked = Path::new("/a/b");
    for kind in [io::ErrorKind::NotFound, io::ErrorKind::Unsupported] {
      let err = landed_at(checked, Err(io::Error::from(kind))).unwrap_err();
      assert_eq!(err.kind(), kind);
    }
  }

  #[test]
  fn landed_at_a_real_file() {
    let t = tree();
    let path = t.d.join("x/a/f");
    let file = fs::File::open(&path).unwrap();
    assert_eq!(landed(&file, &path).unwrap(), Landed::Same);
  }

  /// A folder on the path renamed after the open: the file reports where
  /// it is now. (Windows doesn't rename a folder with a file open in it.)
  #[cfg(unix)]
  #[test]
  fn landed_after_a_rename_is_moved() {
    let t = tree();
    let path = t.d.join("x/a/f");
    let file = fs::File::open(&path).unwrap();
    fs::rename(t.d.join("x"), t.d.join("y")).unwrap();
    assert_eq!(
      landed(&file, &path).unwrap(),
      Landed::Moved(t.d.join("y/a/f"))
    );
  }

  /// A path differing only in case reaches the same file on a
  /// case-insensitive volume, but isn't the name the file has: `Moved`, so
  /// the op checks the real name too (a resolved path has the real case,
  /// so this doesn't happen to one from `check_open`).
  #[cfg(any(target_os = "macos", target_os = "ios"))]
  #[test]
  fn landed_by_a_case_variant_is_moved_to_the_real_name() {
    let t = tree();
    let variant = t.d.join("X/A/F");
    let Ok(file) = fs::File::open(&variant) else {
      return; // a case-sensitive volume
    };
    assert_eq!(
      landed(&file, &variant).unwrap(),
      Landed::Moved(t.d.join("x/a/f"))
    );
  }

  #[cfg(any(target_os = "linux", target_os = "android"))]
  #[test]
  fn landed_by_a_deleted_file_is_not_found() {
    let t = tree();
    let path = t.d.join("x/a/f");
    let file = fs::File::open(&path).unwrap();
    fs::remove_file(&path).unwrap();
    let err = landed(&file, &path).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
  }

  #[cfg(unix)]
  #[test]
  fn open_no_symlinks_refuses_a_symlinked_folder() {
    let t = tree();
    let through_link = t.d.join("hold_link/a/f");
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if !openat2_available() {
      // The O_NOFOLLOW fallback follows a folder link; `landed` then
      // reports where the open really went.
      let file = open_no_symlinks(&through_link, OpenOptions::read()).unwrap();
      assert_eq!(
        landed(&file, &through_link).unwrap(),
        Landed::Moved(t.d.join("secret/f"))
      );
      return;
    }
    let err = open_no_symlinks(&through_link, OpenOptions::read()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    let file =
      open_no_symlinks(&t.d.join("x/a/f"), OpenOptions::read()).unwrap();
    assert_eq!(read_to_string(file), "public");
  }

  fn check<'a>(
    permissions: &PermissionsContainer,
    path: &'a Path,
  ) -> Result<CheckedPath<'a>, ende_permissions::PermissionCheckError> {
    permissions.check_open(Cow::Borrowed(path), OpenAccessKind::Read, None)
  }

  /// The race, one step at a time: check `d/x/a/f`, swap a folder on the
  /// path for a symlink into the denied folder, then open what was
  /// checked. The open is refused, or lands elsewhere and the check of
  /// where it landed denies it; it never yields the denied contents.
  #[test]
  fn a_folder_swapped_for_a_symlink_after_the_check_is_refused() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    assert!(checked.canonicalized());
    t.swap_in_link();
    assert!(applies(&checked, &OpenOptions::read()));
    match open_verified(OpenOptions::read(), &checked) {
      Ok(file) => panic!("opened {:?}", read_to_string(file)),
      Err(FsError::Moved(real)) => {
        assert_eq!(real, t.d.join("secret/f"));
        check(&permissions, &real).unwrap_err();
      }
      Err(FsError::Io(err)) => {
        assert_eq!(err.kind(), io::ErrorKind::NotFound)
      }
      Err(err) => panic!("unexpected {err:?}"),
    }
    // Before the fix, the plain open followed the link.
    #[cfg(unix)]
    let custom_flags = Some(libc::O_NOFOLLOW);
    #[cfg(not(unix))]
    let custom_flags = None;
    let plain = crate::std_fs::open_options(OpenOptions {
      custom_flags,
      ..OpenOptions::read()
    });
    assert_eq!(read_to_string(plain.open(&*checked).unwrap()), "SECRET");
  }

  /// A rename (no symlink) between check and open: the file is reported
  /// where it really is, for the op to check there.
  #[cfg(unix)]
  #[test]
  fn a_folder_renamed_after_the_open_reports_moved() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    let file = open_no_symlinks(&checked, OpenOptions::read()).unwrap();
    fs::rename(t.d.join("x"), t.d.join("y")).unwrap();
    assert_eq!(
      landed(&file, &checked).unwrap(),
      Landed::Moved(t.d.join("y/a/f"))
    );
  }

  #[test]
  fn an_unchanged_path_opens() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    let file = open_verified(OpenOptions::read(), &checked).unwrap();
    assert_eq!(read_to_string(file), "public");
  }

  /// The op's second step: a move into the denied folder is checked
  /// there and refused, naming the path as asked for.
  #[test]
  fn retry_moved_denies_where_the_path_led() {
    let t = tree();
    let permissions = t.permissions();
    // Joined per component so the message check below matches on Windows,
    // where "x/a/f" would keep its forward slashes.
    let path = t.d.join("x").join("a").join("f");
    let checked = check(&permissions, &path).unwrap();
    let secret = t.d.join("secret/f");
    let mut attempts = 0;
    let err =
      retry_moved(&permissions, &checked, OpenAccessKind::Read, "t", |_| {
        attempts += 1;
        Err::<(), _>(FsError::Moved(secret.clone()))
      })
      .unwrap_err();
    assert_eq!(attempts, 1);
    let message = err.to_string();
    assert!(!message.contains("secret"), "{message}");
    assert!(message.contains(&*path.to_string_lossy()), "{message}");
  }

  /// A move somewhere allowed: tried once more there.
  #[test]
  fn retry_moved_tries_once_more_where_allowed() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    let moved = t.d.join("hold_link");
    let mut tried = Vec::new();
    let result =
      retry_moved(&permissions, &checked, OpenAccessKind::Read, "t", |p| {
        tried.push(p.to_path_buf());
        if tried.len() == 1 {
          Err(FsError::Moved(moved.clone()))
        } else {
          Ok(())
        }
      })
      .unwrap();
    assert!(result.is_ok());
    assert_eq!(tried, vec![path.clone(), moved]);
  }

  /// Moved again on the second attempt: reported, not retried further.
  #[test]
  fn retry_moved_reports_a_second_move() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    let moved = t.d.join("hold_link");
    let mut attempts = 0;
    let result =
      retry_moved(&permissions, &checked, OpenAccessKind::Read, "t", |_| {
        attempts += 1;
        Err::<(), _>(FsError::Moved(moved.clone()))
      })
      .unwrap();
    assert_eq!(attempts, 2);
    let err = result.unwrap_err();
    assert_eq!(
      err.to_string(),
      "the path changed while it was being opened"
    );
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
  }

  /// Unresolved paths (`-A`, or `unsafe_new`) and writes aren't verified.
  #[test]
  fn applies_only_to_resolved_read_only_opens() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    let write = OpenOptions {
      write: true,
      ..OpenOptions::read()
    };
    assert!(!applies(&checked, &write));
    assert!(!applies(
      &CheckedPath::unsafe_new(Cow::Borrowed(&path)),
      &OpenOptions::read()
    ));
  }
}
