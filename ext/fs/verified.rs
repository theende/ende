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
//!
//! A write never truncates on open: the file is truncated once it is known
//! to be the one checked. A create (always with `O_CREAT`, so Linux's
//! `fs.protected_regular` and `fs.protected_fifos` still apply) is one open
//! refusing symlinks anywhere on the path, so nothing is created through a
//! folder swapped for a symlink. A `createNew`, and every create where only
//! the final component can refuse a symlink (Linux without `openat2`),
//! opens the checked path's folder instead (no symlinks anywhere on it,
//! and it must be where it was checked) and then the file by its name in
//! that folder, not following a symlink there: nothing is created in a
//! folder the check didn't see, and a `createNew` that finds a move hasn't
//! created the file it would then find in its way. Writes and creates are
//! verified on macOS and Linux only for now.
//!
//! Ops that read a path's metadata or list it by its name (stat, lstat,
//! readLink, readDir, chdir, realPath) refuse symlinks on the way too,
//! without opening the file itself: a stat resolves the path in the one
//! call that reads the metadata, readDir and chdir open the folder and ask
//! it where it is, and readLink reads the link by its name in its folder,
//! opened as a `createNew` opens it. These are verified on macOS and Linux
//! only for now.

#![allow(clippy::disallowed_methods, reason = "file system implementation")]

use std::borrow::Cow;
#[cfg(unix)]
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use ende_io::fs::FsError;
use ende_io::fs::FsResult;
#[cfg(unix)]
use ende_io::fs::FsStat;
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
/// `check_open` resolved (never under `-A`, which skips resolving), and on
/// Windows for now only read-only opens (writes and creates there come in
/// a later stage). `/dev` stays unverified, as before: its pipes
/// (`/dev/fd/N`, `/dev/stdin`) have no path to ask the file for. That
/// leaves the writable folders there (`/dev/shm`, `/dev/mqueue` on Linux)
/// unverified too; on Linux `check_open` doesn't resolve `/dev` paths
/// anyway.
pub(crate) fn applies(path: &CheckedPath, options: &OpenOptions) -> bool {
  let read_only = options.read
    && !options.write
    && !options.append
    && !options.create
    && !options.create_new
    && !options.truncate;
  (cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
  )) || (cfg!(windows) && read_only))
    && path.canonicalized()
    && !(cfg!(unix) && path.starts_with("/dev"))
}

/// Opens the checked path `path`, refusing a symlink anywhere on it, and
/// fails with [`FsError::Moved`] if the file opened isn't at `path` (before
/// truncating it, or creating it; see the module docs).
pub(crate) fn open_verified(
  options: OpenOptions,
  path: &CheckedPath,
) -> FsResult<fs::File> {
  // Truncated below, once verified. Where std's OpenOptions refuses to
  // truncate (without write access, or when appending), it's left to the
  // open to refuse.
  let truncate =
    options.truncate && options.write && !options.append && !options.create_new;
  let options = OpenOptions {
    truncate: options.truncate && !truncate,
    ..options
  };
  #[cfg(unix)]
  let file = if options.create_new
    || (options.create && !refuses_symlinks_on_the_way())
  {
    create_verified(options, path)?
  } else {
    verified(open_no_symlinks(path, options)?, path)?
  };
  // Windows has no flag to refuse symlinks on the way: they're followed,
  // and `landed` catches where they lead.
  #[cfg(not(unix))]
  let file =
    verified(crate::std_fs::open_path_with_options(options, path)?, path)?;
  // O_TRUNC leaves what isn't a regular file (a FIFO, a terminal) as it
  // is; so does this.
  if truncate
    && let Err(err) = file.set_len(0)
    && file.metadata()?.is_file()
  {
    return Err(err.into());
  }
  Ok(file)
}

/// Opens the checked path `path` for reading, as `Ende.readFile` opens it:
/// for a module loader reading a local import where
/// `PermissionsContainer::check_file_import` resolved it.
pub fn open_read(path: &CheckedPath) -> FsResult<fs::File> {
  crate::std_fs::open_with_checked_path(OpenOptions::read(), path)
}

/// `file`, opened by the checked path `path`, if that is where it is.
fn verified(file: fs::File, path: &Path) -> FsResult<fs::File> {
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

/// Creates or opens the checked path `path` by its name in its folder: the
/// folder is opened with no symlink anywhere on its path and must be where
/// it was checked ([`FsError::Moved`] to the file's name where it is now,
/// otherwise), and the name in it isn't followed if it is a symlink.
#[cfg(unix)]
fn create_verified(options: OpenOptions, path: &Path) -> FsResult<fs::File> {
  let Some((dir, leaf)) = open_parent_verified(path)? else {
    return verified(open_no_symlinks(path, options)?, path);
  };
  Ok(open_leaf(&dir, leaf, options)?)
}

/// Opens the folder holding the checked path `path`, with no symlink
/// anywhere on its path, for acting on `path`'s last component by its name
/// in it. The folder must be where it was checked: [`FsError::Moved`] to
/// the last component's name where the folder is now, otherwise. `None`
/// for a path without a last component (`/`).
#[cfg(unix)]
fn open_parent_verified(path: &Path) -> FsResult<Option<(fs::File, &OsStr)>> {
  let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
    return Ok(None);
  };
  let dir = open_no_symlinks(parent, read_options(FOLDER_FLAGS))?;
  match verified(dir, parent) {
    Err(FsError::Moved(real)) => Err(FsError::Moved(real.join(leaf))),
    result => Ok(Some((result?, leaf))),
  }
}

/// Options to open read-only with `flags` (a folder with [`FOLDER_FLAGS`]).
#[cfg(unix)]
fn read_options(flags: libc::c_int) -> OpenOptions {
  OpenOptions {
    read: true,
    custom_flags: Some(flags),
    ..Default::default()
  }
}

/// Whether an op acting on the checked path `path` by its name (stat,
/// lstat, readLink, readDir, chdir, realPath) is verified: as [`applies`]
/// for a read, on macOS and Linux only for now.
#[cfg(unix)]
pub(crate) fn applies_by_name(path: &CheckedPath) -> bool {
  cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
  )) && path.canonicalized()
    && !path.starts_with("/dev")
}

/// The metadata of the checked path `path` itself, not following a symlink
/// there, with no symlink on the way to it: one there since the check
/// fails the call as `NotFound` (see [`open_no_symlinks`]). The checked
/// path of an lstat has its folder resolved and its last component as
/// asked for (`OpenAccessKind::ReadNoFollowLeaf`).
///
/// macOS: `fstatat` with `AT_SYMLINK_NOFOLLOW_ANY` (macOS 11+) resolves
/// the path once, in the call that reads the metadata, so there is nothing
/// to verify after; no file is opened, so no read access is needed and a
/// FIFO doesn't wait.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn lstat(path: &Path) -> FsResult<FsStat> {
  // From <sys/fcntl.h>; not in libc.
  const AT_SYMLINK_NOFOLLOW_ANY: libc::c_int = 0x0800;
  let flags = nix::fcntl::AtFlags::from_bits_retain(AT_SYMLINK_NOFOLLOW_ANY);
  let stat = nix::sys::stat::fstatat(nix::fcntl::AT_FDCWD, path, flags)
    .map_err(|err| symlink_as_not_found(err.into()))?;
  Ok(fs_stat_of(&stat))
}

/// Linux: the path is opened with `O_PATH` (no access needed, a FIFO
/// doesn't wait) and `O_NOFOLLOW` (a symlink as its last component is
/// opened itself), by `openat2` refusing symlinks on the way, so there is
/// nothing to verify after. Without `openat2`, only the last component
/// refuses one, and where the file landed is checked (see [`verified`]).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn lstat(path: &Path) -> FsResult<FsStat> {
  let file =
    open_no_symlinks(path, read_options(libc::O_PATH | libc::O_NOFOLLOW))?;
  let file = if openat2_available() {
    file
  } else {
    verified(file, path)?
  };
  Ok(FsStat::from_std(file.metadata()?))
}

/// Other Unix: not verified (see [`applies_by_name`]).
#[cfg(all(
  unix,
  not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
  ))
))]
pub(crate) fn lstat(path: &Path) -> FsResult<FsStat> {
  Ok(FsStat::from_std(fs::symlink_metadata(path)?))
}

/// `FsStat::from_std` for a `stat` from the OS, which can't be turned into
/// a `std::fs::Metadata`. Keep the two in step.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn fs_stat_of(stat: &libc::stat) -> FsStat {
  // Milliseconds since the epoch, truncated toward it, as `from_std` has
  // them.
  let msec = |sec: libc::time_t, nsec: libc::c_long| {
    Some(((sec as i128 * 1_000_000_000 + nsec as i128) / 1_000_000) as i64)
  };
  let kind = stat.st_mode & libc::S_IFMT;
  FsStat {
    is_file: kind == libc::S_IFREG,
    is_directory: kind == libc::S_IFDIR,
    is_symlink: kind == libc::S_IFLNK,
    size: stat.st_size as u64,
    mtime: msec(stat.st_mtime, stat.st_mtime_nsec),
    atime: msec(stat.st_atime, stat.st_atime_nsec),
    birthtime: msec(stat.st_birthtime, stat.st_birthtime_nsec),
    // Seconds since the epoch; 0 means unknown.
    ctime: (stat.st_ctime != 0).then(|| stat.st_ctime * 1000),
    dev: stat.st_dev as u64,
    ino: Some(stat.st_ino),
    mode: stat.st_mode as u32,
    nlink: Some(stat.st_nlink as u64),
    uid: stat.st_uid,
    gid: stat.st_gid,
    rdev: stat.st_rdev as u64,
    blksize: stat.st_blksize as u64,
    blocks: Some(stat.st_blocks as u64),
    is_block_device: kind == libc::S_IFBLK,
    is_char_device: kind == libc::S_IFCHR,
    is_fifo: kind == libc::S_IFIFO,
    is_socket: kind == libc::S_IFSOCK,
  }
}

/// The metadata of the checked path `path`, as [`lstat`] reads it. A
/// resolved path doesn't end in a symlink unless it is dangling: one there
/// isn't followed, and isn't found, as a dangling one isn't.
#[cfg(unix)]
pub(crate) fn stat(path: &Path) -> FsResult<FsStat> {
  let stat = lstat(path)?;
  if stat.is_symlink {
    return Err(io::Error::from_raw_os_error(libc::ENOENT).into());
  }
  Ok(stat)
}

/// The real path of the checked path `path`: `path` itself, once [`stat`]
/// finds it with no symlink on it.
#[cfg(unix)]
pub(crate) fn realpath(path: &Path) -> FsResult<PathBuf> {
  stat(path)?;
  Ok(path.to_path_buf())
}

/// The target of the symlink at the checked path `path`, read by its name
/// in its verified folder (see [`open_parent_verified`]).
#[cfg(unix)]
pub(crate) fn read_link(path: &Path) -> FsResult<PathBuf> {
  let Some((dir, leaf)) = open_parent_verified(path)? else {
    return Ok(fs::read_link(path)?);
  };
  let target = nix::fcntl::readlinkat(&dir, leaf).map_err(io::Error::from)?;
  Ok(PathBuf::from(target))
}

/// The entries of the folder at the checked path `path` (see
/// [`open_dir`]). Entries that can't be read are left out, as `RealFs`
/// lists a folder by name.
#[cfg(unix)]
pub(crate) fn read_dir(path: &Path) -> FsResult<Vec<crate::FsDirEntry>> {
  Ok(open_dir(path)?.filter_map(Result::ok).collect())
}

/// Opens the folder at the checked path `path` to list it, with no symlink
/// anywhere on its path; it must be where it was checked.
#[cfg(unix)]
pub(crate) fn open_dir(path: &Path) -> FsResult<DirEntries> {
  let dir = open_no_symlinks(path, read_options(libc::O_DIRECTORY))?;
  let dir = verified(dir, path)?;
  Ok(DirEntries {
    // A second descriptor of the folder, to ask an entry's type by its
    // name in it; the first one is the listing's.
    folder: dir.try_clone()?,
    entries: nix::dir::Dir::from_fd(dir.into())
      .map_err(io::Error::from)?
      .into_iter(),
    failed: false,
  })
}

/// The entries of a folder [`open_dir`] opened, as `RealFs` lists them:
/// `.` and `..` left out, and a type the listing doesn't give asked of the
/// entry itself, not following a symlink; one that can't be told is false.
/// `I` is the folder's listing (another one in tests).
#[cfg(unix)]
#[derive(Debug)]
pub(crate) struct DirEntries<I = nix::dir::OwningIter> {
  entries: I,
  folder: fs::File,
  /// Set at the first error, where the listing ends, as std's does:
  /// reading on could repeat a lasting error forever.
  failed: bool,
}

#[cfg(unix)]
impl<I> Iterator for DirEntries<I>
where
  I: Iterator<Item = nix::Result<nix::dir::Entry>>,
{
  type Item = io::Result<crate::FsDirEntry>;

  fn next(&mut self) -> Option<Self::Item> {
    use nix::dir::Type;

    if self.failed {
      return None;
    }
    loop {
      let entry = match self.entries.next()? {
        Ok(entry) => entry,
        Err(err) => {
          self.failed = true;
          return Some(Err(err.into()));
        }
      };
      let name = entry.file_name();
      if matches!(name.to_bytes(), b"." | b"..") {
        continue;
      }
      let (is_file, is_directory, is_symlink) = match entry.file_type() {
        Some(t) => (t == Type::File, t == Type::Directory, t == Type::Symlink),
        None => match nix::sys::stat::fstatat(
          &self.folder,
          name,
          nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
        ) {
          Ok(stat) => {
            let kind = stat.st_mode & libc::S_IFMT;
            (
              kind == libc::S_IFREG,
              kind == libc::S_IFDIR,
              kind == libc::S_IFLNK,
            )
          }
          Err(_) => (false, false, false),
        },
      };
      return Some(Ok(crate::FsDirEntry {
        name: String::from_utf8_lossy(name.to_bytes()).into_owned(),
        is_file,
        is_directory,
        is_symlink,
      }));
    }
  }
}

/// Makes the folder at the checked path `path` the working directory,
/// opened with no symlink anywhere on its path and where it was checked.
#[cfg(unix)]
pub(crate) fn chdir(path: &Path) -> FsResult<()> {
  let dir = open_no_symlinks(path, read_options(FOLDER_FLAGS))?;
  let dir = verified(dir, path)?;
  nix::unistd::fchdir(&dir).map_err(io::Error::from)?;
  Ok(())
}

/// Whether [`open_no_symlinks`] refuses a symlink anywhere on the path,
/// not only as its final component.
#[cfg(unix)]
fn refuses_symlinks_on_the_way() -> bool {
  #[cfg(any(target_os = "linux", target_os = "android"))]
  {
    openat2_available()
  }
  #[cfg(not(any(target_os = "linux", target_os = "android")))]
  {
    cfg!(any(target_os = "macos", target_os = "ios"))
  }
}

/// Opens a folder to open names in it, with no read access needed
/// (`O_SEARCH`, `O_PATH`), as creating a file in it needs none.
#[cfg(any(target_os = "macos", target_os = "ios"))]
const FOLDER_FLAGS: libc::c_int = libc::O_SEARCH;
#[cfg(any(target_os = "linux", target_os = "android"))]
const FOLDER_FLAGS: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;
#[cfg(all(
  unix,
  not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
  ))
))]
const FOLDER_FLAGS: libc::c_int = libc::O_DIRECTORY;

/// Opens `leaf`, a name in the folder `dir`, not following it if it is a
/// symlink (that fails as `NotFound`, as in [`open_no_symlinks`]).
#[cfg(unix)]
fn open_leaf(
  dir: &fs::File,
  leaf: &OsStr,
  options: OpenOptions,
) -> io::Result<fs::File> {
  use nix::fcntl::OFlag;
  use nix::sys::stat::Mode;

  let flags = OFlag::from_bits_retain(open_flags(&options)? | libc::O_NOFOLLOW);
  let mode = Mode::from_bits_truncate(
    (options.mode.unwrap_or(0o666) & 0o777) as libc::mode_t,
  );
  let fd = nix::fcntl::openat(dir, leaf, flags, mode)
    .map_err(|err| symlink_as_not_found(err.into()))?;
  Ok(fs::File::from(fd))
}

/// The `open(2)` flags for `options`, refusing (`EINVAL`) what std's
/// `OpenOptions` refuses: no access mode, or creating or truncating
/// without write access, or truncating while appending.
#[cfg(unix)]
fn open_flags(options: &OpenOptions) -> io::Result<libc::c_int> {
  let invalid = || io::Error::from_raw_os_error(libc::EINVAL);
  let access = match (options.read, options.write, options.append) {
    (true, false, false) => libc::O_RDONLY,
    (false, true, false) => libc::O_WRONLY,
    (true, true, false) => libc::O_RDWR,
    (false, _, true) => libc::O_WRONLY | libc::O_APPEND,
    (true, _, true) => libc::O_RDWR | libc::O_APPEND,
    (false, false, false) => return Err(invalid()),
  };
  let refused = match (options.write, options.append) {
    (true, false) => false,
    (false, false) => options.truncate || options.create || options.create_new,
    (_, true) => options.truncate && !options.create_new,
  };
  if refused {
    return Err(invalid());
  }
  let creation = match (options.create, options.truncate, options.create_new) {
    (_, _, true) => libc::O_CREAT | libc::O_EXCL,
    (true, true, false) => libc::O_CREAT | libc::O_TRUNC,
    (true, false, false) => libc::O_CREAT,
    (false, true, false) => libc::O_TRUNC,
    (false, false, false) => 0,
  };
  let custom = options.custom_flags.unwrap_or(0) & !libc::O_ACCMODE;
  Ok(access | creation | custom | libc::O_CLOEXEC)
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
  open_no_symlinks_unix(path, options).map_err(symlink_as_not_found)
}

#[cfg(unix)]
fn symlink_as_not_found(err: io::Error) -> io::Error {
  if err.raw_os_error() == Some(libc::ELOOP) {
    io::Error::from_raw_os_error(libc::ENOENT)
  } else {
    err
  }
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

  let flags = OFlags::from_bits_retain(open_flags(&options)? as _);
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

  /// Unresolved paths (`-A`, or `unsafe_new`) aren't verified; writes are,
  /// except on Windows (for now).
  #[test]
  fn applies_only_to_resolved_paths() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    let write = OpenOptions {
      write: true,
      ..OpenOptions::read()
    };
    assert_eq!(applies(&checked, &write), cfg!(unix));
    assert!(!applies(
      &CheckedPath::unsafe_new(Cow::Borrowed(&path)),
      &OpenOptions::read()
    ));
    assert!(!applies(
      &CheckedPath::unsafe_new(Cow::Borrowed(&path)),
      &write
    ));
  }

  impl Tree {
    /// `d` joined with `parts`, one component at a time.
    #[cfg(unix)]
    fn at(&self, parts: &[&str]) -> PathBuf {
      parts
        .iter()
        .fold(self.d.clone(), |path, part| path.join(part))
    }

    /// Writes allowed in `d`, denied in `d/secret`.
    #[cfg(unix)]
    fn write_permissions(&self) -> PermissionsContainer {
      let parser =
        RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_read: Some(vec![self.d.to_string_lossy().into_owned()]),
          allow_write: Some(vec![self.d.to_string_lossy().into_owned()]),
          deny_write: Some(vec![
            self.at(&["secret"]).to_string_lossy().into_owned(),
          ]),
          ..Default::default()
        },
      )
      .unwrap();
      PermissionsContainer::new(Arc::new(parser), perms)
    }

    #[cfg(unix)]
    fn secret(&self) -> String {
      fs::read_to_string(self.at(&["secret", "f"])).unwrap()
    }

    /// What `d/secret` holds besides `f`.
    #[cfg(unix)]
    fn created_in_secret(&self) -> Vec<String> {
      fs::read_dir(self.at(&["secret"]))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != "f")
        .collect()
    }
  }

  #[cfg(unix)]
  fn check_write<'a>(
    permissions: &PermissionsContainer,
    path: &'a Path,
  ) -> CheckedPath<'a> {
    let checked = permissions
      .check_open(Cow::Borrowed(path), OpenAccessKind::Write, None)
      .unwrap();
    assert!(checked.canonicalized());
    checked
  }

  /// What `Ende.writeFile` opens with: create, truncate.
  #[cfg(unix)]
  fn write_file_options() -> OpenOptions {
    OpenOptions::write(true, false, false, None)
  }

  /// The open was refused, or it landed in `d/secret` and the check there
  /// denies it.
  #[cfg(unix)]
  fn assert_refused(
    result: FsResult<fs::File>,
    permissions: &PermissionsContainer,
  ) {
    match result {
      Ok(_) => panic!("opened"),
      Err(FsError::Moved(real)) => {
        permissions
          .check_open(Cow::Borrowed(&real), OpenAccessKind::Write, None)
          .unwrap_err();
      }
      // Linux without openat2 opens the folder with O_NOFOLLOW only: a
      // symlink there as its last component isn't a folder.
      Err(FsError::Io(err)) => assert!(
        matches!(
          err.kind(),
          io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
        "{err:?}"
      ),
      Err(err) => panic!("unexpected {err:?}"),
    }
  }

  /// The race for a write, one step at a time: check `d/x/a/f`, swap a
  /// folder on the path for a symlink into `d/secret`, where writes are
  /// denied, then open what was checked to write it. The denied file is
  /// neither opened nor truncated.
  #[cfg(unix)]
  #[test]
  fn a_write_after_a_swap_leaves_the_denied_file_as_it_was() {
    for options in [
      OpenOptions::write(false, false, false, None),
      OpenOptions::write(false, true, false, None),
      write_file_options(),
    ] {
      let t = tree();
      let permissions = t.write_permissions();
      let path = t.at(&["x", "a", "f"]);
      let checked = check_write(&permissions, &path);
      t.swap_in_link();
      assert_refused(
        crate::std_fs::open_with_checked_path(options, &checked),
        &permissions,
      );
      assert_eq!(t.secret(), "SECRET", "{options:?}");
    }
  }

  /// The race for a create: check `d/x/a/new`, swap `d/x` so that `a`
  /// links into `d/secret`, then create what was checked. Nothing appears
  /// in `d/secret`.
  #[cfg(unix)]
  #[test]
  fn nothing_is_created_under_a_swapped_folder() {
    for options in [
      write_file_options(),
      OpenOptions::write(true, false, true, None),
      OpenOptions::write(true, true, false, None),
      OpenOptions {
        read: true,
        create: true,
        ..Default::default()
      },
    ] {
      let t = tree();
      let permissions = t.write_permissions();
      let path = t.at(&["x", "a", "new"]);
      let checked = check_write(&permissions, &path);
      t.swap_in_link();
      assert_refused(
        crate::std_fs::open_with_checked_path(options, &checked),
        &permissions,
      );
      assert_eq!(t.created_in_secret(), Vec::<String>::new(), "{options:?}");
    }
  }

  /// A path that opens, but at another name (macOS's Data-volume form of a
  /// path reports its firmlinked form): `Moved`, before anything is
  /// truncated, or created by a `createNew` (whose second attempt would
  /// otherwise find it in its way).
  #[cfg(any(target_os = "macos", target_os = "ios"))]
  #[test]
  fn a_moved_write_neither_truncates_nor_creates_new() {
    let t = tree();
    let data = PathBuf::from("/System/Volumes/Data")
      .join(t.d.strip_prefix("/").unwrap());
    if !data.exists() {
      return;
    }
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(vec![data.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let file = data.join("x").join("a").join("f");
    let checked = check_write(&permissions, &file);
    match open_verified(write_file_options(), &checked) {
      Err(FsError::Moved(real)) => {
        assert_eq!(real, t.at(&["x", "a", "f"]))
      }
      other => panic!("unexpected {other:?}"),
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "public");
    let new = data.join("x").join("a").join("new");
    let checked = check_write(&permissions, &new);
    let create_new = OpenOptions::write(true, false, true, None);
    match open_verified(create_new, &checked) {
      Err(FsError::Moved(real)) => {
        assert_eq!(real, t.at(&["x", "a", "new"]))
      }
      other => panic!("unexpected {other:?}"),
    }
    assert!(!new.exists());
  }

  /// A FIFO opened to write with truncate (as `Ende.writeFile` opens) is
  /// written, not refused: O_TRUNC leaves a FIFO as it is.
  #[cfg(unix)]
  #[test]
  fn a_write_to_a_fifo_is_not_truncated() {
    use std::io::Write;

    let t = tree();
    let permissions = t.write_permissions();
    let fifo = t.at(&["x", "a", "fifo"]);
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let reader = {
      let fifo = fifo.clone();
      std::thread::spawn(move || fs::read_to_string(fifo).unwrap())
    };
    let checked = check_write(&permissions, &fifo);
    let mut file =
      crate::std_fs::open_with_checked_path(write_file_options(), &checked)
        .unwrap();
    file.write_all(b"through").unwrap();
    drop(file);
    assert_eq!(reader.join().unwrap(), "through");
  }

  /// Unchanged paths: truncating, appending, the mode of a new file and
  /// `createNew` on an existing one behave as before.
  #[cfg(unix)]
  #[test]
  fn writes_to_an_unchanged_path_behave_as_before() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let t = tree();
    let permissions = t.write_permissions();
    let open = |options: OpenOptions, path: &Path| {
      crate::std_fs::open_with_checked_path(
        options,
        &check_write(&permissions, path),
      )
    };
    let f = t.at(&["x", "a", "f"]);
    let mut file = open(write_file_options(), &f).unwrap();
    file.write_all(b"new").unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "new");
    let mut file =
      open(OpenOptions::write(false, true, false, None), &f).unwrap();
    file.write_all(b"er").unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "newer");
    let err =
      open(OpenOptions::write(true, false, true, None), &f).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    let created = t.at(&["x", "a", "created"]);
    open(OpenOptions::write(true, false, true, Some(0o600)), &created).unwrap();
    let mode = fs::metadata(&created).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let read_created = t.at(&["x", "a", "read_created"]);
    let options = OpenOptions {
      read: true,
      create: true,
      ..Default::default()
    };
    assert_eq!(read_to_string(open(options, &read_created).unwrap()), "");
    // Truncating needs write access, as std's OpenOptions has it.
    let options = OpenOptions {
      read: true,
      truncate: true,
      ..Default::default()
    };
    let err = open(options, &f).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(fs::read_to_string(&f).unwrap(), "newer");
  }

  impl Tree {
    /// Adds what only `d/secret` holds: the file `only` (4321 bytes) and
    /// the symlink `link` to `target`.
    #[cfg(unix)]
    fn with_markers(self) -> Self {
      fs::write(self.at(&["secret", "only"]), "x".repeat(4321)).unwrap();
      std::os::unix::fs::symlink("target", self.at(&["secret", "link"]))
        .unwrap();
      self
    }
  }

  /// The checks the metadata ops make (see `READ_RESOLVED` in `ops.rs`).
  #[cfg(unix)]
  fn check_kind<'a>(
    permissions: &PermissionsContainer,
    path: &'a Path,
    kind: OpenAccessKind,
  ) -> CheckedPath<'a> {
    let checked = permissions
      .check_open(Cow::Borrowed(path), kind, None)
      .unwrap();
    assert!(checked.canonicalized());
    checked
  }

  /// A metadata op was refused, or it landed in `d/secret` and the check
  /// there denies it; it never describes what is there.
  #[cfg(unix)]
  fn assert_metadata_refused<T: std::fmt::Debug>(
    result: FsResult<T>,
    permissions: &PermissionsContainer,
    kind: OpenAccessKind,
    op: &str,
  ) {
    match result {
      Ok(value) => panic!("{op} gave {value:?}"),
      Err(FsError::Moved(real)) => {
        permissions
          .check_open(Cow::Borrowed(&real), kind, None)
          .expect_err(op);
      }
      // Linux without openat2 opens the folder with O_NOFOLLOW only: a
      // symlink there as its last component isn't a folder.
      Err(FsError::Io(err)) => assert!(
        matches!(
          err.kind(),
          io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
        "{op}: {err:?}"
      ),
      Err(err) => panic!("{op}: unexpected {err:?}"),
    }
  }

  /// The race for the metadata and listing ops, one step at a time: check
  /// a path under `d/x/a`, swap `d/x` so that `a` links into `d/secret`,
  /// where reads are denied, then act on what was checked. Nothing that is
  /// only in `d/secret` is described, listed or resolved.
  #[cfg(unix)]
  #[test]
  fn metadata_after_a_swap_never_describes_the_denied_folder() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let leaf = OpenAccessKind::ReadNoFollowLeaf;
    let follow = OpenAccessKind::Read;
    type Op = fn(&CheckedPath) -> FsResult<String>;
    let ops: [(&str, &[&str], OpenAccessKind, Op); 6] = [
      ("stat", &["x", "a", "only"], follow, |p| {
        RealFs.stat_sync(p).map(|s| s.size.to_string())
      }),
      ("lstat", &["x", "a", "link"], leaf, |p| {
        RealFs.lstat_sync(p).map(|s| s.is_symlink.to_string())
      }),
      ("readLink", &["x", "a", "link"], leaf, |p| {
        RealFs.read_link_sync(p).map(|t| t.display().to_string())
      }),
      ("realPath", &["x", "a", "only"], follow, |p| {
        RealFs.realpath_sync(p).map(|t| t.display().to_string())
      }),
      ("readDir", &["x", "a"], follow, |p| {
        RealFs.read_dir_sync(p).map(|entries| {
          let names = entries.into_iter().map(|e| e.name);
          names.collect::<Vec<_>>().join(",")
        })
      }),
      ("readDir async", &["x", "a"], follow, |p| {
        let runtime = tokio::runtime::Builder::new_current_thread()
          .enable_all()
          .build()
          .unwrap();
        let names = runtime.block_on(async {
          let read_dir = RealFs.read_dir_async(p.as_owned()).await?;
          let mut names = Vec::new();
          while let Some(entry) = read_dir.next().await? {
            names.push(entry.name);
          }
          FsResult::Ok(names)
        });
        names.map(|names| names.join(","))
      }),
    ];
    for (op, parts, kind, act) in ops {
      let t = tree().with_markers();
      let permissions = t.permissions();
      let path = t.at(parts);
      let checked = check_kind(&permissions, &path, kind);
      t.swap_in_link();
      assert_metadata_refused(act(&checked), &permissions, kind, op);
    }
  }

  /// Held by every test that changes the working directory, which the
  /// tests running alongside share.
  #[cfg(unix)]
  static CWD: std::sync::Mutex<()> = std::sync::Mutex::new(());

  /// `RealFs::chdir` to `checked`, then back: its result, and the working
  /// directory before and after it.
  #[cfg(unix)]
  fn chdir_and_back(checked: &CheckedPath) -> (FsResult<()>, PathBuf, PathBuf) {
    use crate::FileSystem;

    let _cwd = CWD.lock().unwrap_or_else(|err| err.into_inner());
    let before = std::env::current_dir().unwrap();
    let result = crate::std_fs::RealFs.chdir(checked);
    let after = std::env::current_dir().unwrap();
    std::env::set_current_dir(&before).unwrap();
    (result, before, after)
  }

  /// `chdir` after the swap: refused, and the working directory stays.
  #[cfg(unix)]
  #[test]
  fn chdir_after_a_swap_stays_put() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.at(&["x", "a"]);
    let checked = check_kind(&permissions, &path, OpenAccessKind::Read);
    t.swap_in_link();
    let (result, cwd, now) = chdir_and_back(&checked);
    assert_eq!(now, cwd);
    assert_metadata_refused(
      result,
      &permissions,
      OpenAccessKind::Read,
      "chdir",
    );
  }

  /// A folder that opens, but at another name (macOS's Data-volume form of
  /// a path reports its firmlinked form): `Moved`, for the op to check
  /// where the path really is. A stat resolves the path in one call and
  /// opens nothing, so it describes the path as asked for, as before.
  #[cfg(any(target_os = "macos", target_os = "ios"))]
  #[test]
  fn listing_by_another_name_reports_moved() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let data = PathBuf::from("/System/Volumes/Data")
      .join(t.d.strip_prefix("/").unwrap());
    if !data.exists() {
      return;
    }
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![data.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let dir = data.join("x").join("a");
    let checked = check_kind(&permissions, &dir, OpenAccessKind::Read);
    match RealFs.read_dir_sync(&checked) {
      Err(FsError::Moved(real)) => assert_eq!(real, t.at(&["x", "a"])),
      other => panic!("unexpected {other:?}"),
    }
    let file = dir.join("f");
    let checked = check_kind(&permissions, &file, OpenAccessKind::Read);
    assert_eq!(RealFs.stat_sync(&checked).map(|stat| stat.size).unwrap(), 6);
  }

  /// A listing ends at its first error, as std's does: reading on could
  /// repeat a lasting one (EIO, a stale handle) forever.
  #[cfg(unix)]
  #[test]
  fn a_listing_ends_at_its_first_error() {
    let t = tree();
    let entries = DirEntries {
      entries: std::iter::repeat_with(|| {
        Err::<nix::dir::Entry, _>(nix::errno::Errno::EIO)
      }),
      folder: fs::File::open(&t.d).unwrap(),
      failed: false,
    };
    let errors = entries
      .take(3)
      .map(|entry| entry.map(|entry| entry.name).unwrap_err().kind())
      .collect::<Vec<_>>();
    assert_eq!(errors, vec![io::Error::from_raw_os_error(libc::EIO).kind()]);
  }

  /// What a stat gives, but the access time, to compare.
  #[cfg(unix)]
  fn fields(stat: &FsStat) -> String {
    format!(
      "{:?}",
      (
        [
          stat.is_file,
          stat.is_directory,
          stat.is_symlink,
          stat.is_block_device,
          stat.is_char_device,
          stat.is_fifo,
          stat.is_socket,
          stat.atime.is_some(),
        ],
        [stat.size, stat.dev, stat.rdev, stat.blksize],
        [stat.ino, stat.nlink, stat.blocks],
        [stat.mtime, stat.birthtime, stat.ctime],
        [stat.mode, stat.uid, stat.gid],
      )
    )
  }

  /// Unchanged paths: the metadata ops give what they gave before. A FIFO
  /// is described without waiting for a writer, and a file without read
  /// access is still described.
  #[cfg(unix)]
  #[test]
  fn metadata_of_an_unchanged_path_behaves_as_before() {
    use std::os::unix::fs::PermissionsExt;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree().with_markers();
    let permissions = t.permissions();
    let follow = |parts: &[&str]| t.at(parts);
    let f = follow(&["x", "a", "f"]);
    let fifo = follow(&["x", "a", "fifo"]);
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let unreadable = follow(&["x", "a", "unreadable"]);
    fs::write(&unreadable, "hidden").unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000))
      .unwrap();
    std::os::unix::fs::symlink("f", follow(&["x", "a", "to_f"])).unwrap();
    std::os::unix::fs::symlink("gone", follow(&["x", "a", "dangling"]))
      .unwrap();

    for path in [&f, &fifo, &unreadable, &follow(&["x", "a"])] {
      let checked = check_kind(&permissions, path, OpenAccessKind::Read);
      let stat = RealFs.stat_sync(&checked).unwrap();
      let expected = FsStat::from_std(fs::metadata(path).unwrap());
      assert_eq!(fields(&stat), fields(&expected), "{}", path.display());
    }
    // A symlink as asked for is followed by the check, so the op gets its
    // target.
    let to_f = follow(&["x", "a", "to_f"]);
    let checked = check_kind(&permissions, &to_f, OpenAccessKind::Read);
    assert_eq!(RealFs.stat_sync(&checked).unwrap().size, 6);
    assert_eq!(RealFs.realpath_sync(&checked).unwrap(), f);
    let dangling = follow(&["x", "a", "dangling"]);
    let checked = check_kind(&permissions, &dangling, OpenAccessKind::Read);
    let err = RealFs.stat_sync(&checked).map(|s| s.size).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    let err = RealFs.realpath_sync(&checked).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    let missing = follow(&["x", "a", "missing"]);
    let checked = check_kind(&permissions, &missing, OpenAccessKind::Read);
    let err = RealFs.stat_sync(&checked).map(|s| s.size).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);

    // lstat and readLink describe the link itself.
    let leaf = OpenAccessKind::ReadNoFollowLeaf;
    let checked = check_kind(&permissions, &to_f, leaf);
    let stat = RealFs.lstat_sync(&checked).unwrap();
    let expected = FsStat::from_std(fs::symlink_metadata(&to_f).unwrap());
    assert_eq!(fields(&stat), fields(&expected));
    assert!(stat.is_symlink);
    assert_eq!(RealFs.read_link_sync(&checked).unwrap(), Path::new("f"));
    let checked = check_kind(&permissions, &f, leaf);
    assert!(RealFs.lstat_sync(&checked).unwrap().is_file);
    let err = RealFs.read_link_sync(&checked).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    // readDir lists every entry with its type.
    let dir = follow(&["x", "a"]);
    let checked = check_kind(&permissions, &dir, OpenAccessKind::Read);
    let mut entries = RealFs
      .read_dir_sync(&checked)
      .unwrap()
      .into_iter()
      .map(|e| (e.name, e.is_file, e.is_directory, e.is_symlink))
      .collect::<Vec<_>>();
    entries.sort();
    let s = |name: &str| name.to_string();
    assert_eq!(
      entries,
      vec![
        (s("dangling"), false, false, true),
        (s("f"), true, false, false),
        (s("fifo"), false, false, false),
        (s("to_f"), false, false, true),
        (s("unreadable"), true, false, false),
      ]
    );

    // chdir moves into the folder.
    let (result, _, now) = chdir_and_back(&checked);
    result.unwrap();
    assert_eq!(now, dir);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o600))
      .unwrap();
  }
}
