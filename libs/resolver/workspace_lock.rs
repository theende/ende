// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) Exclusive locks that let commands run in parallel take turns
//! instead of overwriting each other's changes.
//!
//! There are two kinds, each an OS file lock (`flock` on Unix, `LockFileEx`
//! on Windows) on a file under `<ENDE_DIR>/locks/`:
//!
//! - the workspace lock ([`workspace_lock_path`]), named after the workspace
//!   root, held by the commands that rewrite the config (`add`, `remove`,
//!   `link`, `unlink`, `outdated --update`) for as long as they change it;
//! - the lockfile lock ([`lockfile_lock_path`]), named after the lockfile
//!   the write goes to (after `--lock`, `lock.path` and symlinks), held only
//!   while a lockfile is re-read, merged and written.
//!
//! A command that holds both took the workspace lock first; the order is
//! always workspace lock, then lockfile lock, never the other way round.
//!
//! The OS releases a lock when the process exits, however it exits, so a
//! crash never leaves one held.
//!
//! A lock belongs to the process, not to a thread: asking for a lock the
//! process already holds (from any thread) never waits, it adds a guard,
//! and the lock is released when the last guard goes. (A second descriptor
//! of the same file would wait on itself on some systems.) Threads of one
//! process are not kept apart by it.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;

use sys_traits::FsFileLock;
use sys_traits::FsFileLockMode;
use sys_traits::FsFileMetadata;
use sys_traits::FsMetadataValue;
use sys_traits::OpenOptions;

struct Held {
  count: usize,
  /// The open lock file; closing it releases the lock.
  _file: Box<dyn std::any::Any + Send>,
}

/// The locks this process holds, by canonical path.
static HELD: Mutex<Option<HashMap<PathBuf, Held>>> = Mutex::new(None);

/// The lock file of the workspace at `workspace_root`.
pub fn workspace_lock_path(
  sys: &impl sys_traits::FsCanonicalize,
  ende_dir_root: &Path,
  workspace_root: &Path,
) -> PathBuf {
  let root = sys
    .fs_canonicalize(workspace_root)
    .map(deno_path_util::strip_unc_prefix)
    .unwrap_or_else(|_| workspace_root.to_path_buf());
  lock_path(ende_dir_root, "workspace", &root)
}

/// The lock file for writing the lockfile at `lockfile_path` (which need
/// not exist yet).
pub fn lockfile_lock_path(
  sys: &impl sys_traits::FsCanonicalize,
  ende_dir_root: &Path,
  lockfile_path: &Path,
) -> PathBuf {
  let path =
    deno_path_util::fs::canonicalize_path_maybe_not_exists(sys, lockfile_path)
      .map(deno_path_util::strip_unc_prefix)
      .unwrap_or_else(|_| lockfile_path.to_path_buf());
  lock_path(ende_dir_root, "lockfile", &path)
}

fn lock_path(ende_dir_root: &Path, kind: &str, key: &Path) -> PathBuf {
  use std::hash::Hasher;

  let mut hasher = twox_hash::XxHash64::default();
  hasher.write(key.to_string_lossy().as_bytes());
  ende_dir_root
    .join("locks")
    .join(format!("{kind}-{:016x}.lock", hasher.finish()))
}

/// Held while it lives (see the module docs).
pub struct WorkspaceLock {
  path: PathBuf,
}

impl WorkspaceLock {
  /// The lock file.
  pub fn path(&self) -> &Path {
    &self.path
  }
}

impl Drop for WorkspaceLock {
  fn drop(&mut self) {
    let mut held = HELD.lock().unwrap();
    let Some(map) = held.as_mut() else {
      return;
    };
    if let Some(entry) = map.get_mut(&self.path) {
      entry.count -= 1;
      if entry.count == 0 {
        map.remove(&self.path);
      }
    }
  }
}

/// Why a lock couldn't be taken.
#[derive(Debug, thiserror::Error)]
#[error("Could not lock '{}': {source}", .path.display())]
pub struct WorkspaceLockError {
  pub path: PathBuf,
  #[source]
  pub source: std::io::Error,
}

/// Takes the lock at `path` (see [`workspace_lock_path`] and
/// [`lockfile_lock_path`]), calling `on_wait` first if another process
/// holds it.
///
/// A new lock file is created 0o666 less the umask, so a cache folder shared
/// by a group can work; an existing one that can't be opened for writing is
/// locked through a read-only descriptor. A symlink is never followed
/// (`O_NOFOLLOW`, or `FILE_FLAG_OPEN_REPARSE_POINT` on Windows), and anything
/// but a regular file is refused, checked on the open descriptor (opened
/// with `O_NONBLOCK` on Unix, so a FIFO can't make it wait).
pub fn lock_workspace<TSys>(
  sys: &TSys,
  path: PathBuf,
  on_wait: impl FnOnce(),
) -> Result<WorkspaceLock, WorkspaceLockError>
where
  TSys: sys_traits::FsOpen
    + sys_traits::FsCreateDirAll
    + sys_traits::FsCanonicalize,
  TSys::File: Send,
{
  let error = |path: &Path, source| WorkspaceLockError {
    path: path.to_path_buf(),
    source,
  };
  if let Some(parent) = path.parent() {
    sys.fs_create_dir_all(parent).map_err(|e| error(&path, e))?;
  }
  let path = match (path.parent(), path.file_name()) {
    (Some(parent), Some(name)) => sys
      .fs_canonicalize(parent)
      .map(|parent| deno_path_util::strip_unc_prefix(parent).join(name))
      .unwrap_or_else(|_| path.clone()),
    _ => path,
  };
  {
    let mut held = HELD.lock().unwrap();
    if let Some(entry) = held.get_or_insert_default().get_mut(&path) {
      entry.count += 1;
      return Ok(WorkspaceLock { path });
    }
  }
  // `HELD` isn't kept locked while waiting below: another thread of this
  // process asking for the same lock meanwhile waits on the OS lock too.
  // O_NONBLOCK too, so a FIFO here is refused below instead of waited on
  // for a writer; `flock` doesn't depend on it.
  #[cfg(unix)]
  let no_follow = Some(libc::O_NOFOLLOW | libc::O_NONBLOCK);
  #[cfg(windows)]
  let no_follow = Some(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
  #[cfg(not(any(unix, windows)))]
  let no_follow = None;
  let mut options = OpenOptions::new();
  options.read = true;
  options.write = true;
  options.create = true;
  options.mode = Some(0o666);
  options.custom_flags = no_follow;
  let mut read_only = OpenOptions::new_read();
  read_only.custom_flags = no_follow;
  let mut file = match sys.fs_open(&path, &options) {
    Ok(file) => file,
    Err(write_err) => sys
      .fs_open(&path, &read_only)
      .map_err(|_| error(&path, write_err))?,
  };
  let is_file = file
    .fs_file_metadata()
    .map(|metadata| metadata.file_type().is_file())
    .map_err(|e| error(&path, e))?;
  if !is_file {
    return Err(error(&path, std::io::Error::other("not a regular file")));
  }
  if let Err(err) = file.fs_file_try_lock(FsFileLockMode::Exclusive) {
    if !is_would_block(&err) {
      return Err(error(&path, err));
    }
    on_wait();
    file
      .fs_file_lock(FsFileLockMode::Exclusive)
      .map_err(|e| error(&path, e))?;
  }
  let mut held = HELD.lock().unwrap();
  let map = held.get_or_insert_default();
  match map.get_mut(&path) {
    Some(entry) => entry.count += 1,
    None => {
      map.insert(
        path.clone(),
        Held {
          count: 1,
          _file: Box::new(file),
        },
      );
    }
  }
  Ok(WorkspaceLock { path })
}

/// Whether a lock attempt failed only because another process holds it.
fn is_would_block(err: &std::io::Error) -> bool {
  if err.kind() == std::io::ErrorKind::WouldBlock {
    return true;
  }
  // ERROR_LOCK_VIOLATION, which `LockFileEx` returns for a held lock.
  cfg!(windows) && err.raw_os_error() == Some(33)
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
mod test {
  use sys_traits::FsOpen;
  use sys_traits::impls::RealSys;

  use super::*;

  fn other_descriptor_can_lock(path: &Path) -> bool {
    let mut other = RealSys.fs_open(path, &OpenOptions::new_read()).unwrap();
    let locked = other.fs_file_try_lock(FsFileLockMode::Exclusive).is_ok();
    if locked {
      other.fs_file_unlock().unwrap();
    }
    locked
  }

  // A process that holds the lock and asks again never waits on itself, and
  // the lock goes only with the last guard, whichever was taken first.
  #[test]
  fn workspace_lock_is_counted_per_process() {
    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let path = dir.path().as_path().join("locks").join("root.lock");
    let first = lock_workspace(&sys, path.clone(), || {}).unwrap();
    let second = lock_workspace(&sys, path.clone(), || {}).unwrap();
    assert!(!other_descriptor_can_lock(&path));
    drop(first);
    assert!(!other_descriptor_can_lock(&path));
    drop(second);
    assert!(other_descriptor_can_lock(&path));
  }

  // The same lock spelled two ways (here through a symlinked folder) is one
  // lock.
  #[cfg(unix)]
  #[test]
  fn workspace_lock_matches_the_canonical_path() {
    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let real = dir.path().as_path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, dir.path().as_path().join("link"))
      .unwrap();
    let first = lock_workspace(&sys, real.join("a.lock"), || {}).unwrap();
    let via_link = lock_workspace(
      &sys,
      dir.path().as_path().join("link").join("a.lock"),
      || panic!("waited on itself"),
    )
    .unwrap();
    assert_eq!(first.path(), via_link.path());
  }

  // `on_wait` runs only when another holder makes this one wait.
  #[test]
  fn workspace_lock_says_when_it_waits() {
    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let path = dir.path().as_path().join("locks").join("root.lock");
    // Free: no waiting.
    drop(lock_workspace(&sys, path.clone(), || panic!("waited")).unwrap());
    // Held through another descriptor: waits until that one lets go.
    let mut other = RealSys.fs_open(&path, &OpenOptions::new_read()).unwrap();
    other.fs_file_lock(FsFileLockMode::Exclusive).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
      lock_workspace(&sys, path, move || tx.send(()).unwrap()).unwrap()
    });
    rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    other.fs_file_unlock().unwrap();
    drop(waiter.join().unwrap());
  }

  // A lock file that can only be read is still locked.
  #[cfg(unix)]
  #[test]
  fn workspace_lock_uses_a_read_only_lock_file() {
    use std::os::unix::fs::PermissionsExt;

    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let path = dir.path().as_path().join("ro.lock");
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))
      .unwrap();
    let lock = lock_workspace(&sys, path.clone(), || {}).unwrap();
    assert!(!other_descriptor_can_lock(&path));
    drop(lock);
  }

  // A lock file that is a symlink isn't followed.
  #[cfg(unix)]
  #[test]
  fn workspace_lock_refuses_a_symlink() {
    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let dir = dir.path().as_path();
    std::fs::write(dir.join("elsewhere"), "").unwrap();
    std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("a.lock"))
      .unwrap();
    assert!(lock_workspace(&sys, dir.join("a.lock"), || {}).is_err());
  }

  // A FIFO at the lock path (even one only readable) is refused at once,
  // not waited on for a writer.
  #[cfg(unix)]
  #[test]
  fn workspace_lock_refuses_a_fifo_without_waiting() {
    let dir = test_util::TempDir::new();
    let path = dir.path().as_path().join("fifo.lock");
    let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: libc call with a NUL-terminated path
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o444) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
      let _ = tx.send(lock_workspace(&RealSys, path, || {}).is_err());
    });
    let refused = rx
      .recv_timeout(std::time::Duration::from_secs(10))
      .expect("lock_workspace hung on a FIFO");
    assert!(refused);
  }

  #[test]
  fn lock_paths_are_per_key_and_kind() {
    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let dir = dir.path().as_path();
    let ende_dir = dir.join("ende");
    let a = workspace_lock_path(&sys, &ende_dir, &dir.join("a"));
    let b = workspace_lock_path(&sys, &ende_dir, &dir.join("b"));
    assert_ne!(a, b);
    assert_eq!(a, workspace_lock_path(&sys, &ende_dir, &dir.join("a")));
    assert_ne!(a, lockfile_lock_path(&sys, &ende_dir, &dir.join("a")));
    assert_eq!(a.parent().unwrap(), ende_dir.join("locks"));
  }

  // The lockfile lock follows the lockfile: a symlink to it shares the
  // target's lock.
  #[cfg(unix)]
  #[test]
  fn lockfile_lock_follows_symlinks() {
    let sys = RealSys;
    let dir = test_util::TempDir::new();
    let dir = dir.path().as_path();
    std::fs::write(dir.join("ende.lock"), "{}").unwrap();
    std::fs::create_dir_all(dir.join("other")).unwrap();
    std::os::unix::fs::symlink(
      dir.join("ende.lock"),
      dir.join("other").join("ende.lock"),
    )
    .unwrap();
    let ende_dir = dir.join("ende");
    assert_eq!(
      lockfile_lock_path(&sys, &ende_dir, &dir.join("ende.lock")),
      lockfile_lock_path(&sys, &ende_dir, &dir.join("other").join("ende.lock")),
    );
  }
}
