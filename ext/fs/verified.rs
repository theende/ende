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
//! created the file it would then find in its way.
//!
//! Ops that read a path's metadata or list it by its name (stat, lstat,
//! readLink, readDir, chdir, realPath) refuse symlinks on the way too,
//! without opening the file itself: a stat resolves the path in the one
//! call that reads the metadata (on macOS before 13, which lacks
//! `AT_SYMLINK_NOFOLLOW_ANY` there, it reads it by its name in its folder,
//! opened as a `createNew` opens it), readDir and chdir open the folder
//! and ask it where it is, and readLink reads the link by its name in its
//! folder, opened as a `createNew` opens it.
//!
//! Windows has no flag to refuse symlinks or junctions on the way: they
//! are followed, and the handle is asked where it is
//! (`GetFinalPathNameByHandleW`, the call that resolved the checked path,
//! so the two have the same long names, case and prefix). A read, a write
//! that creates nothing, a stat and a realPath are checked that way; an
//! lstat and a readLink open the last component itself (a symlink or
//! junction there isn't followed) and check that handle, which also gives
//! the long name a short name or case variant asked for stands for; a
//! readDir lists the folder through the handle it checked, and a chdir
//! checks the folder the working directory became (by the path as asked
//! for). A create opens the folder first, checked the same way, and
//! creates the last component by its path while holding the folder open
//! without `FILE_SHARE_DELETE`: the folder can't be renamed or removed
//! meanwhile, nor can the folders above it while a handle under them is
//! open (cap-std acts by path under the same hold). It doesn't follow a
//! symlink or junction as the last component, and the created file is
//! checked where it landed too.
//!
//! Ops that change a path (mkdir, remove, rename, link, symlink, truncate)
//! act on its last component by its name in its folder, opened as a
//! `createNew` opens it, with the `*at` calls, never following a symlink
//! there: the new folders of a recursive mkdir are each opened that way in
//! turn, and a recursive remove walks the tree from the folder without
//! following a symlink in it. chmod, chown and utime follow a symlink, so
//! the check resolves the path whole and they act on it with no symlink
//! anywhere on it (on Linux, through `/proc/self/fd`, or not verified
//! where `/proc` isn't mounted). copyFile reads the file a read opens and
//! writes the one a write opens or creates. For a rename, link or copy,
//! [`FsError::DestinationMoved`] tells a move of the second path from one
//! of the first.
//!
//! On Windows these hold the checked path's folder as a create does and act
//! relative to its handle (`NtCreateFile` and `NtSetInformationFile` with a
//! `RootDirectory`), not by a path: mkdir creates the name in it; remove,
//! rename, link, truncate, chmod and utime open the last component itself
//! there and check that handle as lstat checks one (a short name or a case
//! variant of a name is `Moved` to the name it has), then delete, rename,
//! link, truncate or set attributes and times through it. A rename's
//! replaced name is checked the same way, and none of them makes a name
//! Win32 takes for a device (`NUL`). An extension's or a sandbox's rename
//! or link checks that its source is what it was told (see `SourceLink`;
//! a junction is a symlink there) through the handle it acts on. A
//! recursive remove walks the tree from the folder's handle, each entry
//! relative to its folder's, without following a link. A copy reads and
//! writes by handle, the named streams too. Win32 makes symlinks by path
//! only: symlink acts by path under the held folder and checks where the
//! link landed, as a create does.

#![allow(clippy::disallowed_methods, reason = "file system implementation")]

use std::borrow::Cow;
#[cfg(any(unix, windows))]
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use ende_io::fs::FsError;
use ende_io::fs::FsResult;
#[cfg(any(unix, windows))]
use ende_io::fs::FsStat;
use ende_permissions::CheckedPath;
use ende_permissions::CheckedPathBuf;
use ende_permissions::OpenAccessKind;
use ende_permissions::PermissionCheckError;
use ende_permissions::PermissionsContainer;

use crate::OpenOptions;
#[cfg(any(unix, windows))]
use crate::interface::SourceLink;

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
  // Windows: compared without a `\\?\` prefix on either side. The real
  // path never has one, the checked path keeps it where the permission
  // check's file system doesn't strip it (`sys_traits/strip_unc` off).
  #[cfg(windows)]
  let (real, checked) = (
    deno_path_util::strip_unc_prefix(real),
    &deno_path_util::strip_unc_prefix(checked.to_path_buf()),
  );
  Ok(if real == *checked {
    Landed::Same
  } else {
    Landed::Moved(real)
  })
}

/// Whether an open of `path` is verified: only for a path `check_open`
/// resolved (never under `-A`, which skips resolving, nor a Windows device
/// path, which it doesn't resolve). `/dev` stays unverified, as before:
/// its pipes (`/dev/fd/N`, `/dev/stdin`) have no path to ask the file for.
/// That leaves the writable folders there (`/dev/shm`, `/dev/mqueue` on
/// Linux) unverified too; on Linux `check_open` doesn't resolve `/dev`
/// paths anyway.
pub(crate) fn applies(path: &CheckedPath) -> bool {
  cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android",
    windows
  )) && path.canonicalized()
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
  // and `landed` catches where they lead. A create goes through the
  // folder, so nothing is created where they lead.
  #[cfg(windows)]
  let file = if options.create || options.create_new {
    create_verified(options, path)?
  } else {
    verified(crate::std_fs::open_path_with_options(options, path)?, path)?
  };
  #[cfg(not(any(unix, windows)))]
  let file =
    verified(crate::std_fs::open_path_with_options(options, path)?, path)?;
  // O_TRUNC leaves what isn't a regular file (a FIFO, a terminal) as it
  // is; so does this.
  if truncate && let Err(err) = file.set_len(0) {
    let metadata = file.metadata()?;
    if metadata.is_file() {
      return Err(err.into());
    }
    // Windows opens a folder to write where Unix refuses it (`EISDIR`);
    // truncating one failed as `CREATE_ALWAYS` fails for it.
    #[cfg(windows)]
    if metadata.is_dir() {
      return Err(
        io::Error::from_raw_os_error(
          windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32,
        )
        .into(),
      );
    }
  }
  Ok(file)
}

/// Opens the checked path `path` for reading, as `Ende.readFile` opens it:
/// for a module loader reading a local import where
/// `PermissionsContainer::check_file_import` resolved it. On Windows it
/// must be a file on a disk: not a pipe (`\\localhost\pipe\x` isn't a
/// device path, so the special-file guard doesn't see it) nor a device.
pub fn open_read(path: &CheckedPath) -> FsResult<fs::File> {
  let file = crate::std_fs::open_with_checked_path(OpenOptions::read(), path)?;
  #[cfg(windows)]
  if !is_disk_file(&file) {
    return Err(
      io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
          "{} is not a file on a disk (a pipe or a device)",
          path.display()
        ),
      )
      .into(),
    );
  }
  Ok(file)
}

/// Whether `file` is a file (or folder) on a disk, not a pipe, a console
/// or another device.
#[cfg(windows)]
fn is_disk_file(file: &fs::File) -> bool {
  use std::os::windows::io::AsRawHandle;

  use windows_sys::Win32::Storage::FileSystem::FILE_TYPE_DISK;
  use windows_sys::Win32::Storage::FileSystem::GetFileType;

  // SAFETY: `file` is open, and its handle borrowed, for the duration of
  // the call.
  unsafe { GetFileType(file.as_raw_handle() as _) == FILE_TYPE_DISK }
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
/// lstat, readLink, readDir, chdir, realPath, and the ops that change a
/// path) is verified: as [`applies`], on macOS, Linux and Windows.
#[cfg(any(unix, windows))]
pub(crate) fn applies_by_name(path: &CheckedPath) -> bool {
  cfg!(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android",
    windows
  )) && path.canonicalized()
    && !(cfg!(unix) && path.starts_with("/dev"))
}

/// The metadata of the checked path `path` itself, not following a symlink
/// there, with no symlink on the way to it: one there since the check
/// fails the call as `NotFound` (see [`open_no_symlinks`]). The checked
/// path of an lstat has its folder resolved and its last component as
/// asked for (`OpenAccessKind::ReadNoFollowLeaf`).
///
/// macOS: `fstatat` with `AT_SYMLINK_NOFOLLOW_ANY` (macOS 13+) resolves
/// the path once, in the call that reads the metadata, so there is nothing
/// to verify after; no file is opened, so no read access is needed and a
/// FIFO doesn't wait. Before macOS 13, by its name in its verified folder
/// (see [`open_parent_verified`]).
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn lstat(path: &Path) -> FsResult<FsStat> {
  use nix::fcntl::AtFlags;

  if !at_symlink_nofollow_any_available() {
    let stat = match open_parent_verified(path)? {
      Some((dir, leaf)) => {
        nix::sys::stat::fstatat(&dir, leaf, AtFlags::AT_SYMLINK_NOFOLLOW)
      }
      // `/`: no symlink on it.
      None => nix::sys::stat::fstatat(
        nix::fcntl::AT_FDCWD,
        path,
        AtFlags::AT_SYMLINK_NOFOLLOW,
      ),
    }
    .map_err(io::Error::from)?;
    return Ok(fs_stat_of(&stat));
  }
  let flags = AtFlags::from_bits_retain(AT_SYMLINK_NOFOLLOW_ANY);
  let stat = nix::sys::stat::fstatat(nix::fcntl::AT_FDCWD, path, flags)
    .map_err(|err| symlink_as_not_found(err.into()))?;
  Ok(fs_stat_of(&stat))
}

/// Whether `fstatat` takes `AT_SYMLINK_NOFOLLOW_ANY` here: not before
/// macOS 13, which refuses it (`EINVAL`). Asked once.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn at_symlink_nofollow_any_available() -> bool {
  #[cfg(test)]
  if tests::NO_AT_SYMLINK_NOFOLLOW_ANY.get() {
    return false;
  }
  static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
  *AVAILABLE.get_or_init(|| {
    let flags = nix::fcntl::AtFlags::from_bits_retain(AT_SYMLINK_NOFOLLOW_ANY);
    !matches!(
      nix::sys::stat::fstatat(nix::fcntl::AT_FDCWD, "/", flags),
      Err(nix::errno::Errno::EINVAL)
    )
  })
}

/// Linux: the path is opened with `O_PATH` (no access needed, a FIFO
/// doesn't wait) and `O_NOFOLLOW` (a symlink as its last component is
/// opened itself), by `openat2` refusing symlinks on the way, so there is
/// nothing to verify after. Without `openat2`, only the last component
/// refuses one, and where the file landed is checked (see [`verified`]).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn lstat(path: &Path) -> FsResult<FsStat> {
  Ok(FsStat::from_std(open_path(path)?.metadata()?))
}

/// Opens the checked path `path` with `O_PATH` and `O_NOFOLLOW`, as
/// [`lstat`] does.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_path(path: &Path) -> FsResult<fs::File> {
  let file =
    open_no_symlinks(path, read_options(libc::O_PATH | libc::O_NOFOLLOW))?;
  Ok(if openat2_available() {
    file
  } else {
    verified(file, path)?
  })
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

/// Opens the folder holding the checked path `path` (see
/// [`open_pinned_dir`]), for acting on `path`'s last component by its path
/// while the folder is held. The folder must be where it was checked:
/// [`FsError::Moved`] to the last component's name where the folder is
/// now, otherwise. `None` for a path without a last component (`C:\`).
#[cfg(windows)]
fn open_parent_verified(path: &Path) -> FsResult<Option<(fs::File, &OsStr)>> {
  let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
    return Ok(None);
  };
  match verified(open_pinned_dir(parent)?, parent) {
    Err(FsError::Moved(real)) => Err(FsError::Moved(real.join(leaf))),
    result => Ok(Some((result?, leaf))),
  }
}

/// Opens the folder at `path`, following symlinks and junctions (where it
/// landed is for the caller to check), and holds it: without
/// `FILE_SHARE_DELETE`, and with `FILE_TRAVERSE` access (which takes part
/// in share checks, as no access at all wouldn't), nothing can rename or
/// remove it while it is open, and NTFS renames none of the folders above
/// it either. `FILE_TRAVERSE` is what `SetCurrentDirectoryW` asks for; no
/// right to list the folder is needed, as none is to create a file in it.
#[cfg(windows)]
fn open_pinned_dir(path: &Path) -> io::Result<fs::File> {
  use std::os::windows::fs::OpenOptionsExt;

  use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
  use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
  use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE;
  use windows_sys::Win32::Storage::FileSystem::FILE_TRAVERSE;

  fs::OpenOptions::new()
    .access_mode(FILE_TRAVERSE)
    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
    .open(path)
}

/// Creates or opens the checked path `path` while its folder is held where
/// it was checked (see [`open_parent_verified`]), not following a symlink
/// or junction as its last component (`NotFound`, as on Unix), and checks
/// where the file landed (see [`verified`]).
#[cfg(windows)]
fn create_verified(
  options: OpenOptions,
  path: &CheckedPath,
) -> FsResult<fs::File> {
  use std::os::windows::fs::MetadataExt;

  use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

  let Some((_parent, _)) = open_parent_verified(path)? else {
    return verified(
      crate::std_fs::open_path_with_options(options, path)?,
      path,
    );
  };
  let file = open_reparse_point(options, path)?;
  let metadata = file.metadata()?;
  // A symlink or a junction (std's `is_symlink` on Windows: a name
  // surrogate).
  if metadata.file_type().is_symlink() {
    return Err(
      io::Error::from_raw_os_error(
        windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND as i32,
      )
      .into(),
    );
  }
  let file = if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
    // Another kind of reparse point (a cloud file's placeholder, a
    // deduplicated file), which its file system filter serves only when
    // opened as usual. It existed already: opened again, not created.
    drop(file);
    let options = OpenOptions {
      create: false,
      create_new: false,
      ..options
    };
    crate::std_fs::open_path_with_options(options, path)?
  } else {
    file
  };
  verified(file, path)
}

/// Opens the checked path `path` with `options`, as
/// `std_fs::open_path_with_options` does, but a reparse point (a symlink,
/// a junction) as its last component is opened itself, not followed.
#[cfg(windows)]
fn open_reparse_point(
  options: OpenOptions,
  path: &CheckedPath,
) -> io::Result<fs::File> {
  use std::os::windows::fs::OpenOptionsExt;

  use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
  use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

  let open = |flags: u32| {
    let mut std_options = crate::std_fs::open_options(options);
    std_options.custom_flags(flags | FILE_FLAG_OPEN_REPARSE_POINT);
    std_options.open(path)
  };
  match open(FILE_FLAG_BACKUP_SEMANTICS) {
    // As `open_path_with_options`: drivers that refuse the flag for a file.
    Err(err)
      if err.raw_os_error() == Some(crate::std_fs::ERROR_INVALID_FUNCTION) =>
    {
      open(0).map_err(|_| err)
    }
    result => result,
  }
}

/// Windows: the metadata of the checked path `path`, read from a handle
/// opened by it (following symlinks and junctions on the way and as its
/// last component, as before) once that handle is where `path` is.
#[cfg(windows)]
pub(crate) fn stat(path: &Path) -> FsResult<FsStat> {
  let file = crate::std_fs::open_for_stat_windows(path, false)?;
  crate::std_fs::fs_stat_of(&verified(file, path)?)
}

/// Windows: the metadata of the checked path `path` itself (its folder
/// resolved, its last component as asked for), read from a handle of the
/// last component itself (a symlink or junction there isn't followed),
/// once that handle is where `path` is. Its long on-disk name must be the
/// one asked for: a short (8.3) name or a case variant of it is
/// [`FsError::Moved`], so the recheck matches deny rules on the name the
/// file has.
#[cfg(windows)]
pub(crate) fn lstat(path: &Path) -> FsResult<FsStat> {
  let link = crate::std_fs::open_for_stat_windows(path, true)?;
  crate::std_fs::fs_stat_of(&verified(link, path)?)
}

/// Windows: the real path of the checked path `path`: `path` itself, once a
/// handle opened by it (as [`stat`] opens one) is there.
#[cfg(windows)]
pub(crate) fn realpath(path: &Path) -> FsResult<PathBuf> {
  verified(crate::std_fs::open_for_stat_windows(path, false)?, path)?;
  Ok(deno_path_util::strip_unc_prefix(path.to_path_buf()))
}

/// Windows: the target of the symlink or junction at the checked path
/// `path`, read from a handle of the link itself, opened and checked as
/// [`lstat`] opens and checks one.
#[cfg(windows)]
pub(crate) fn read_link(path: &Path) -> FsResult<PathBuf> {
  let link = crate::std_fs::open_for_stat_windows(path, true)?;
  Ok(reparse_target(&verified(link, path)?)?)
}

/// The target stored in the symlink or junction `link` (opened itself), as
/// `std::fs::read_link` gives it: the substitute name, with its `\??\`
/// prefix (an absolute target) made `\\?\`, then a plain path where std
/// makes one (see [`user_path`]).
#[cfg(windows)]
fn reparse_target(link: &fs::File) -> io::Result<PathBuf> {
  use std::os::windows::ffi::OsStringExt;
  use std::os::windows::io::AsRawHandle;

  use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;
  use windows_sys::Win32::System::IO::DeviceIoControl;

  // From winioctl.h and winnt.h; not in the windows-sys features used.
  const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
  const MAXIMUM_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;
  const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
  const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
  const SYMLINK_FLAG_RELATIVE: u32 = 1;
  const LEGACY_MAX_PATH: usize = 260;

  let mut buf = vec![0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE];
  let mut len = 0u32;
  // SAFETY: `link` is open for the duration of the call, `buf` is
  // writable for its length, and the call is synchronous.
  let ok = unsafe {
    DeviceIoControl(
      link.as_raw_handle() as _,
      FSCTL_GET_REPARSE_POINT,
      std::ptr::null(),
      0,
      buf.as_mut_ptr().cast(),
      buf.len() as u32,
      &mut len,
      std::ptr::null_mut(),
    )
  };
  if ok == 0 {
    return Err(io::Error::last_os_error());
  }
  // REPARSE_DATA_BUFFER: tag (u32), data length (u16), reserved (u16),
  // then the substitute name's offset and length (u16 each, in bytes,
  // into the path buffer), the print name's, and for a symlink its flags
  // (u32), then the path buffer.
  let buf = &buf[..(len as usize).min(buf.len())];
  let malformed =
    || io::Error::new(io::ErrorKind::InvalidData, "malformed reparse data");
  let u16_at = |at: usize| {
    buf
      .get(at..at + 2)
      .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
      .ok_or_else(malformed)
  };
  let u32_at = |at: usize| {
    buf
      .get(at..at + 4)
      .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
      .ok_or_else(malformed)
  };
  let (path_buffer, relative) = match u32_at(0)? {
    IO_REPARSE_TAG_SYMLINK => (20, u32_at(16)? & SYMLINK_FLAG_RELATIVE != 0),
    IO_REPARSE_TAG_MOUNT_POINT => (16, false),
    _ => {
      return Err(io::Error::other("Unsupported reparse point type"));
    }
  };
  let start = path_buffer + u16_at(8)?;
  let name = buf.get(start..start + u16_at(10)?).ok_or_else(malformed)?;
  let mut wide = name
    .chunks_exact(2)
    .map(|b| u16::from_le_bytes([b[0], b[1]]))
    .collect::<Vec<_>>();
  let nt_prefix = [b'\\', b'?', b'?', b'\\'].map(u16::from);
  if relative || !wide.starts_with(&nt_prefix) {
    return Ok(PathBuf::from(std::ffi::OsString::from_wide(&wide)));
  }
  // `\??\` to `\\?\` (a verbatim path).
  wide[1] = u16::from(b'\\');
  let user = user_path(wide, |path| {
    let path = path.iter().copied().chain([0]).collect::<Vec<_>>();
    let mut buf = vec![0u16; LEGACY_MAX_PATH + 1];
    // SAFETY: `path` is NUL-terminated and `buf` writable for its length.
    let len = unsafe {
      GetFullPathNameW(
        path.as_ptr(),
        buf.len() as u32,
        buf.as_mut_ptr(),
        std::ptr::null_mut(),
      )
    } as usize;
    (len > 0 && len < buf.len()).then(|| buf[..len].to_vec())
  });
  Ok(PathBuf::from(std::ffi::OsString::from_wide(&user)))
}

/// A verbatim (`\\?\`) path as `std::fs::read_link` gives it: a drive
/// path (`\\?\C:\...`) or a UNC path (`\\?\UNC\server\...`) without
/// the prefix where `full_path` (`GetFullPathNameW`) gives that form back
/// unchanged and it fits in `MAX_PATH`; otherwise as it is (a volume
/// GUID path, a name Win32 would rewrite, such as one with a trailing dot).
#[cfg(any(windows, test))]
fn user_path(
  verbatim: Vec<u16>,
  full_path: impl FnOnce(&[u16]) -> Option<Vec<u16>>,
) -> Vec<u16> {
  const LEGACY_MAX_PATH: usize = 260;
  let [sep, query, colon] = [b'\\', b'?', b':'].map(u16::from);
  let unc = [b'U', b'N', b'C'].map(u16::from);
  // As std, which counts the terminating NUL.
  if verbatim.len() + 1 > LEGACY_MAX_PATH {
    return verbatim;
  }
  let plain = match &verbatim[..] {
    [a, b, q, c, _, d, e, ..]
      if [*a, *b, *q, *c, *d, *e] == [sep, sep, query, sep, colon, sep] =>
    {
      verbatim[4..].to_vec()
    }
    [a, b, q, c, u, n, k, d, ..]
      if [*a, *b, *q, *c, *d] == [sep, sep, query, sep, sep]
        && [*u, *n, *k] == unc =>
    {
      [sep].iter().chain(&verbatim[7..]).copied().collect()
    }
    _ => return verbatim,
  };
  if full_path(&plain).as_deref() == Some(&plain[..]) {
    plain
  } else {
    verbatim
  }
}

/// Windows: the entries of the folder at the checked path `path` (see
/// [`open_dir`]). Entries that can't be read are left out, as `RealFs`
/// lists a folder by name.
#[cfg(windows)]
pub(crate) fn read_dir(path: &Path) -> FsResult<Vec<crate::FsDirEntry>> {
  Ok(open_dir(path)?.filter_map(Result::ok).collect())
}

/// Windows: opens the folder at the checked path `path` to list it, once
/// it is where it was checked, and lists it through that handle
/// (`GetFileInformationByHandleEx`), not by its path: the listing is of the
/// folder checked, whatever its path leads to since.
#[cfg(windows)]
pub(crate) fn open_dir(path: &Path) -> FsResult<DirEntries> {
  use std::os::windows::fs::OpenOptionsExt;

  use windows_sys::Win32::Foundation::ERROR_DIRECTORY;
  use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
  use windows_sys::Win32::Storage::FileSystem::FILE_LIST_DIRECTORY;
  use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;

  let dir = fs::OpenOptions::new()
    .access_mode(FILE_LIST_DIRECTORY | SYNCHRONIZE)
    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
    .open(path)?;
  let dir = verified(dir, path)?;
  if !dir.metadata()?.is_dir() {
    // As `std::fs::read_dir` fails for what isn't a folder.
    return Err(io::Error::from_raw_os_error(ERROR_DIRECTORY as i32).into());
  }
  Ok(DirEntries::of(dir))
}

/// The size of a [`DirEntries`] batch.
#[cfg(windows)]
const DIR_BUFFER_BYTES: usize = 64 * 1024;

/// The entries of a folder [`open_dir`] opened, as `RealFs` lists them:
/// `.` and `..` left out, names decoded lossily, and a symlink or a
/// junction (a name surrogate) neither a file nor a folder, as std's
/// `FileType` has them.
#[cfg(windows)]
pub(crate) struct DirEntries {
  dir: fs::File,
  /// A batch of `FILE_FULL_DIR_INFO` records.
  buf: Vec<u8>,
  /// The byte offset of the next record in `buf`, while there is one.
  at: Option<usize>,
  /// Set once a batch has been read.
  started: bool,
  /// Set at the end of the listing or its first error, where it ends.
  done: bool,
}

#[cfg(windows)]
impl std::fmt::Debug for DirEntries {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("DirEntries")
      .field("dir", &self.dir)
      .finish_non_exhaustive()
  }
}

/// An entry of a folder [`DirEntries`] lists: its name as stored, and
/// whether it is a symlink or junction (a name surrogate) or a folder.
#[cfg(windows)]
struct RawEntry {
  name: Vec<u16>,
  is_symlink: bool,
  is_folder: bool,
}

#[cfg(windows)]
impl Iterator for DirEntries {
  type Item = io::Result<crate::FsDirEntry>;

  fn next(&mut self) -> Option<Self::Item> {
    use std::os::windows::ffi::OsStringExt;

    self.next_raw().map(|entry| {
      let RawEntry {
        name,
        is_symlink,
        is_folder,
      } = entry?;
      Ok(crate::FsDirEntry {
        name: std::ffi::OsString::from_wide(&name)
          .to_string_lossy()
          .into_owned(),
        is_file: !is_symlink && !is_folder,
        is_directory: !is_symlink && is_folder,
        is_symlink,
      })
    })
  }
}

#[cfg(windows)]
impl DirEntries {
  /// The listing of the folder `dir`, from its first entry (a handle a
  /// listing has read from goes on where it stopped).
  fn of(dir: fs::File) -> Self {
    DirEntries {
      dir,
      buf: vec![0; DIR_BUFFER_BYTES],
      at: None,
      started: false,
      done: false,
    }
  }

  /// The next entry but `.` and `..`, its name as stored (not decoded).
  fn next_raw(&mut self) -> Option<io::Result<RawEntry>> {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    use windows_sys::Win32::Storage::FileSystem::FILE_FULL_DIR_INFO;
    use windows_sys::Win32::Storage::FileSystem::FileFullDirectoryInfo;
    use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandleEx;

    // A reparse tag that stands for another name (a symlink, a junction).
    const NAME_SURROGATE: u32 = 0x2000_0000;

    loop {
      if let Some(at) = self.at {
        // The record's fields are read from its bytes, so a record a
        // driver didn't align is read as well as one it did.
        let field = |offset: usize| {
          self
            .buf
            .get(at + offset..at + offset + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let record = (|| {
          let name_at = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
          let name_len =
            field(std::mem::offset_of!(FILE_FULL_DIR_INFO, FileNameLength))?
              as usize;
          let name = self
            .buf
            .get(at + name_at..at + name_at + name_len)?
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect::<Vec<_>>();
          Some((
            name,
            field(std::mem::offset_of!(FILE_FULL_DIR_INFO, FileAttributes))?,
            field(std::mem::offset_of!(FILE_FULL_DIR_INFO, EaSize))?,
            field(std::mem::offset_of!(FILE_FULL_DIR_INFO, NextEntryOffset))?
              as usize,
          ))
        })();
        let Some((name, attributes, tag, next)) = record else {
          self.done = true;
          self.at = None;
          return Some(Err(io::Error::from(io::ErrorKind::InvalidData)));
        };
        self.at = (next != 0).then_some(at + next);
        let dot = u16::from(b'.');
        if name == [dot] || name == [dot, dot] {
          continue;
        }
        // For a reparse point, `EaSize` holds its tag.
        return Some(Ok(RawEntry {
          name,
          is_symlink: attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && tag & NAME_SURROGATE != 0,
          is_folder: attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        }));
      }
      if self.done {
        return None;
      }
      // SAFETY: `dir` is open for the duration of the call and `buf` is
      // writable for its length in bytes.
      let ok = unsafe {
        GetFileInformationByHandleEx(
          self.dir.as_raw_handle() as _,
          FileFullDirectoryInfo,
          self.buf.as_mut_ptr().cast(),
          self.buf.len() as u32,
        )
      };
      let first = !std::mem::replace(&mut self.started, true);
      if ok == 0 {
        self.done = true;
        let err = io::Error::last_os_error();
        let end = match err.raw_os_error().map(|code| code as u32) {
          Some(ERROR_NO_MORE_FILES) => true,
          // A folder with no `.` and `..` (an empty FAT or exFAT root, some
          // redirectors) has nothing to give the first time; std's listing
          // takes it as empty too.
          Some(ERROR_FILE_NOT_FOUND) => first,
          _ => false,
        };
        return (!end).then_some(Err(err));
      }
      self.at = Some(0);
    }
  }
}

/// Windows: makes the folder at the checked path `path` the working
/// directory by the path as asked for (a mapped or `subst` drive, a short
/// name or a junction stays in it, as before), then checks the folder the
/// working directory now is: if it isn't where `path` is, the working
/// directory goes back to what it was and the op gets [`FsError::Moved`].
/// A path checked again after a move (whose asked-for form is the
/// original one, in `<>`) is used as checked.
#[cfg(windows)]
pub(crate) fn chdir(path: &CheckedPath) -> FsResult<()> {
  let asked =
    <CheckedPath as AsRef<ende_permissions::PathWithRequested>>::as_ref(path)
      .requested
      .as_deref()
      .map(Path::new)
      // `<` can't be in a Windows path: a blind check's display name.
      .filter(|asked| !asked.as_os_str().as_encoded_bytes().starts_with(b"<"))
      .unwrap_or(path);
  let before = std::env::current_dir()?;
  std::env::set_current_dir(asked)?;
  // "." resolves by the working directory's path as set (ntdll uses its
  // handle only for longer relative names), so this checks where that
  // path leads now; a link flipped there and back between the two calls
  // isn't seen (see the plan's known limits).
  let here = crate::std_fs::open_for_stat_windows(Path::new("."), false)
    .and_then(|here| landed(&here, path));
  if matches!(here, Ok(Landed::Same)) {
    return Ok(());
  }
  if let Err(err) = std::env::set_current_dir(&before) {
    // Not left in a folder no check approved: the checked path itself, if
    // that can be set.
    let fallback = match std::env::set_current_dir(path) {
      Ok(()) => format!("it is now {}", path.display()),
      Err(err) => format!("neither could {} be set: {err}", path.display()),
    };
    let what = match &here {
      Ok(_) => "the path changed while it was being opened".to_string(),
      Err(err) => format!("the working directory couldn't be checked: {err}"),
    };
    return Err(
      io::Error::other(format!(
        "{what}, and the working directory couldn't be set back to {} \
         ({err}); {fallback}",
        before.display()
      ))
      .into(),
    );
  }
  match here? {
    Landed::Same => Ok(()),
    Landed::Moved(real) => Err(FsError::Moved(real)),
  }
}

/// From <sys/fcntl.h> (macOS 13+); not in libc. For `fstatat`: no symlink
/// anywhere on the path, a symlink as its last component described itself.
#[cfg(any(target_os = "macos", target_os = "ios"))]
const AT_SYMLINK_NOFOLLOW_ANY: libc::c_int = 0x0800;

/// [`FsError::Moved`] of the second path of an op on two (a rename's new
/// name, say) as [`FsError::DestinationMoved`], for the op to tell which
/// path to check again.
pub fn as_destination(err: FsError) -> FsError {
  match err {
    FsError::Moved(real) => FsError::DestinationMoved(real),
    err => err,
  }
}

/// Makes the folder at the checked path `path` (its folder resolved, its
/// last component as asked for) by its name in its folder (see
/// [`open_parent_verified`]). With `recursive`, the missing folders on the
/// way are made the same way, each in the one before it (see
/// [`mkdir_all`]), and an existing folder at `path` is fine.
#[cfg(unix)]
pub(crate) fn mkdir(path: &Path, recursive: bool, mode: u32) -> FsResult<()> {
  let found = if recursive {
    open_parent_making(path, mode)?
  } else {
    open_parent_verified(path)?
  };
  let Some((dir, leaf)) = found else {
    return crate::std_fs::mkdir(path, recursive, Some(mode));
  };
  match mkdirat(&dir, leaf, mode) {
    // As `create_dir_all`, a folder there already is fine, a link to one
    // too (nothing is made there).
    Err(err)
      if recursive
        && err.kind() == io::ErrorKind::AlreadyExists
        && nix::sys::stat::fstatat(
          &dir,
          leaf,
          nix::fcntl::AtFlags::empty(),
        )
        .is_ok_and(|stat| stat.st_mode & libc::S_IFMT == libc::S_IFDIR) =>
    {
      Ok(())
    }
    result => Ok(result?),
  }
}

/// The folder at `path` (no symlink on its path, where it was checked),
/// made with `mode` where it and its parents are missing: each folder is
/// made by its name in the one before it, then opened there without
/// following a symlink, so one swapped in since fails (with
/// `AlreadyExists`, as `create_dir_all` fails for what isn't a folder).
#[cfg(unix)]
fn mkdir_all(path: &Path, mode: u32) -> FsResult<fs::File> {
  let Some((dir, leaf)) = open_parent_making(path, mode)? else {
    let dir = open_no_symlinks(path, read_options(FOLDER_FLAGS))?;
    return verified(dir, path);
  };
  let exists = match mkdirat(&dir, leaf, mode) {
    Ok(()) => None,
    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Some(err),
    Err(err) => return Err(err.into()),
  };
  let flags = FOLDER_FLAGS | libc::O_NOFOLLOW | libc::O_CLOEXEC;
  match nix::fcntl::openat(
    &dir,
    leaf,
    nix::fcntl::OFlag::from_bits_retain(flags),
    nix::sys::stat::Mode::empty(),
  ) {
    Ok(fd) => Ok(fs::File::from(fd)),
    Err(err) => Err(exists.unwrap_or_else(|| err.into()).into()),
  }
}

/// [`open_parent_verified`], making the folder where it is missing, with
/// its missing parents, as [`mkdir_all`] makes them.
#[cfg(unix)]
fn open_parent_making(
  path: &Path,
  mode: u32,
) -> FsResult<Option<(fs::File, &OsStr)>> {
  match open_parent_verified(path) {
    Err(FsError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
      // Has a parent: its folder is missing.
      let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
        return Err(err.into());
      };
      Ok(Some((
        mkdir_all(parent, mode).map_err(moved_with(leaf))?,
        leaf,
      )))
    }
    found => found,
  }
}

/// [`FsError::Moved`] of a folder as the move of `leaf` in it.
#[cfg(any(unix, windows))]
fn moved_with(leaf: &OsStr) -> impl FnOnce(FsError) -> FsError + '_ {
  move |err| match err {
    FsError::Moved(real) => FsError::Moved(real.join(leaf)),
    err => err,
  }
}

/// Makes the missing folders on the way to the checked path `path`, as a
/// recursive [`mkdir`] makes them (a move is [`FsError::Moved`] to where
/// `path` is now), for a write that creates `path` in them: `ende test
/// --update-snapshots` with a custom location.
pub fn create_parent_dirs(path: &CheckedPath) -> FsResult<()> {
  let Some(parent) = path.parent() else {
    return Ok(());
  };
  #[cfg(unix)]
  if applies_by_name(path)
    && let Some(leaf) = path.file_name()
  {
    return mkdir_all(parent, 0o777).map(drop).map_err(moved_with(leaf));
  }
  #[cfg(windows)]
  if applies_by_name(path)
    && let Some(leaf) = path.file_name()
  {
    return mkdir_all(parent).map(drop).map_err(moved_with(leaf));
  }
  Ok(fs::create_dir_all(parent)?)
}

#[cfg(unix)]
fn mkdirat(dir: &fs::File, leaf: &OsStr, mode: u32) -> io::Result<()> {
  let mode = nix::sys::stat::Mode::from_bits_truncate(mode as libc::mode_t);
  Ok(nix::sys::stat::mkdirat(dir, leaf, mode)?)
}

/// Removes what is at the checked path `path` by its name in its folder
/// (see [`open_parent_verified`]): a folder (with `recursive`, and all it
/// holds, never following a symlink in it), or anything else, a symlink
/// itself.
#[cfg(unix)]
pub(crate) fn remove(path: &Path, recursive: bool) -> FsResult<()> {
  use nix::unistd::UnlinkatFlags;

  let Some((dir, leaf)) = open_parent_verified(path)? else {
    return crate::std_fs::remove(path, recursive);
  };
  let stat = nix::sys::stat::fstatat(
    &dir,
    leaf,
    nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
  )
  .map_err(io::Error::from)?;
  let flags = if stat.st_mode & libc::S_IFMT == libc::S_IFDIR {
    if recursive {
      // Walks the tree from the folder with the `*at` calls, opening each
      // folder in it without following a symlink (one there is removed
      // itself).
      cap_std::fs::Dir::from_std_file(dir).remove_dir_all(leaf)?;
      return Ok(());
    }
    UnlinkatFlags::RemoveDir
  } else {
    UnlinkatFlags::NoRemoveDir
  };
  nix::unistd::unlinkat(&dir, leaf, flags).map_err(io::Error::from)?;
  Ok(())
}

/// The folders holding the checked paths `from` and `to`, each opened as
/// [`open_parent_verified`] opens one (on Windows, as
/// [`open_parent_folder`] does), with their last components; a move of
/// `to` is [`FsError::DestinationMoved`]. `None` if either has no last
/// component (`/`).
#[cfg(any(unix, windows))]
#[allow(clippy::type_complexity, reason = "a pair of folders and names")]
fn open_parents_verified<'a>(
  from: &'a Path,
  to: &'a Path,
) -> FsResult<Option<((fs::File, &'a OsStr), (fs::File, &'a OsStr))>> {
  #[cfg(unix)]
  let open = open_parent_verified;
  #[cfg(windows)]
  let open = open_parent_folder;
  let from = open(from)?;
  let to = open(to).map_err(as_destination)?;
  Ok(from.zip(to))
}

/// Renames the checked path `from` to the checked path `to`, each by its
/// name in its folder (see [`open_parents_verified`]), if what is at
/// `from` is what `source` says (see [`check_source`]).
#[cfg(unix)]
pub(crate) fn rename(
  from: &Path,
  to: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  let Some(((from_dir, from_leaf), (to_dir, to_leaf))) =
    open_parents_verified(from, to)?
  else {
    return Ok(fs::rename(from, to)?);
  };
  let _turn = move_turn(source);
  check_source(&from_dir, from_leaf, from, source)?;
  #[cfg(test)]
  before_act(from);
  nix::fcntl::renameat(&from_dir, from_leaf, &to_dir, to_leaf)
    .map_err(io::Error::from)?;
  Ok(())
}

/// Makes the checked path `to` a hard link to the checked path `from`, each
/// by its name in its folder (see [`open_parents_verified`]). A symlink at
/// `from` is linked itself, not followed, as `std::fs::hard_link` links
/// it (`linkat` with no flags: `from_leaf` is a name in a verified folder,
/// with nothing on the way to follow).
#[cfg(unix)]
pub(crate) fn link(
  from: &Path,
  to: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  let Some(((from_dir, from_leaf), (to_dir, to_leaf))) =
    open_parents_verified(from, to)?
  else {
    return Ok(fs::hard_link(from, to)?);
  };
  let _turn = move_turn(source);
  check_source(&from_dir, from_leaf, from, source)?;
  #[cfg(test)]
  before_act(from);
  let flags = nix::fcntl::AtFlags::empty();
  nix::unistd::linkat(&from_dir, from_leaf, &to_dir, to_leaf, flags)
    .map_err(io::Error::from)?;
  Ok(())
}

/// The target of the symlink at `leaf` in the folder `dir`, as stored in
/// the link, or `None` for what isn't a symlink.
#[cfg(unix)]
pub(crate) fn link_at(
  dir: impl std::os::fd::AsFd,
  leaf: &OsStr,
) -> io::Result<Option<PathBuf>> {
  let dir = dir.as_fd();
  let stat = nix::sys::stat::fstatat(
    dir,
    leaf,
    nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
  )?;
  if stat.st_mode & libc::S_IFMT != libc::S_IFLNK {
    return Ok(None);
  }
  Ok(Some(PathBuf::from(nix::fcntl::readlinkat(dir, leaf)?)))
}

/// Whether what is at `leaf` in `dir`, the folder of the checked path
/// `from`, is what `source` says; [`FsError::Moved`] to `from` otherwise,
/// for the op to check it again and look once more. Run holding
/// [`move_turn`] until the op has acted: another extension's or sandbox's
/// rename or link could otherwise put a different link there in between
/// (one checked from its own destination's folder, where it may lead
/// somewhere else than from this op's), or into the folder there.
#[cfg(unix)]
pub(crate) fn check_source(
  dir: impl std::os::fd::AsFd,
  leaf: &OsStr,
  from: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  if *source == SourceLink::Any {
    return Ok(());
  }
  let dir = dir.as_fd();
  let stat = nix::sys::stat::fstatat(
    dir,
    leaf,
    nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
  )
  .map_err(io::Error::from)?;
  let kind = stat.st_mode & libc::S_IFMT;
  let same = match source {
    SourceLink::Any => true,
    SourceLink::NotALink => kind != libc::S_IFLNK,
    SourceLink::File => kind != libc::S_IFLNK && kind != libc::S_IFDIR,
    SourceLink::Folder(seen) => {
      kind == libc::S_IFDIR && labelled_moves() == *seen
    }
    SourceLink::To(target) => {
      kind == libc::S_IFLNK
        && Path::new(
          &nix::fcntl::readlinkat(dir, leaf).map_err(io::Error::from)?,
        ) == target
    }
  };
  if same {
    Ok(())
  } else {
    Err(FsError::Moved(from.to_path_buf()))
  }
}

/// How many labelled moves that can carry a link (of a symlink or a
/// folder: see [`MoveTurn`]) have been made, for a rename of a folder to
/// tell whether one landed since it walked the folder (see
/// [`SourceLink::Folder`]).
#[cfg(any(unix, windows))]
static LABELLED_MOVES: std::sync::atomic::AtomicU64 =
  std::sync::atomic::AtomicU64::new(0);

/// See [`LABELLED_MOVES`]: read before a rename walks the folder it moves.
#[cfg(any(unix, windows))]
pub(crate) fn labelled_moves() -> u64 {
  LABELLED_MOVES.load(std::sync::atomic::Ordering::SeqCst)
}

/// Every extension's and sandbox's rename or link (told what its source
/// holds: `source` isn't [`SourceLink::Any`]) holds this from its look at
/// its source (see [`check_source`]) until it has acted, so none lands
/// between another's look and act. App threads (`Any`) don't take it.
#[cfg(any(unix, windows))]
pub(crate) fn move_turn(source: &SourceLink) -> Option<MoveTurn> {
  static MOVES: std::sync::Mutex<()> = std::sync::Mutex::new(());
  (*source != SourceLink::Any).then(|| MoveTurn {
    carries_links: matches!(source, SourceLink::To(_) | SourceLink::Folder(_)),
    _turn: MOVES.lock().unwrap_or_else(|err| err.into_inner()),
  })
}

/// A labelled move's turn (see [`move_turn`]). A move of a symlink or a
/// folder, which may put a link into a folder another rename has walked,
/// counts in [`labelled_moves`] as its turn ends, still holding it, moved
/// or not.
#[cfg(any(unix, windows))]
pub(crate) struct MoveTurn {
  carries_links: bool,
  _turn: std::sync::MutexGuard<'static, ()>,
}

#[cfg(any(unix, windows))]
impl Drop for MoveTurn {
  fn drop(&mut self) {
    if self.carries_links {
      LABELLED_MOVES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
  }
}

/// Tests: held by each test that sets the labelled write guard or makes
/// labelled moves: the tests running alongside would see them (a folder
/// rename looks again when one lands in between; see [`labelled_moves`]).
#[cfg(all(test, any(unix, windows)))]
pub(crate) static TEST_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Tests: what runs between a move's look at its source and its act, for
/// the move of the source given (see [`set_before_act`]).
#[cfg(all(test, any(unix, windows)))]
type BeforeAct = Vec<(PathBuf, Box<dyn FnOnce() + Send>)>;

#[cfg(all(test, any(unix, windows)))]
static BEFORE_ACT: std::sync::Mutex<BeforeAct> =
  std::sync::Mutex::new(Vec::new());

/// Tests: runs `hook` between the look and the act of the next rename or
/// link of `from`.
#[cfg(all(test, any(unix, windows)))]
pub(crate) fn set_before_act(from: PathBuf, hook: Box<dyn FnOnce() + Send>) {
  BEFORE_ACT.lock().unwrap().push((from, hook));
}

#[cfg(all(test, any(unix, windows)))]
fn before_act(from: &Path) {
  let hook = {
    let mut hooks = BEFORE_ACT.lock().unwrap();
    let index = hooks.iter().position(|(path, _)| path == from);
    index.map(|index| hooks.remove(index).1)
  };
  if let Some(hook) = hook {
    hook();
  }
}

/// The target of the symlink at the checked path `path` (its folder
/// resolved, its last component as asked for), as stored in the link, read
/// by its name in its folder (see [`open_parent_verified`]); `None` for
/// what isn't a symlink (on Windows: neither a symlink nor a junction). For
/// an extension's or a sandbox's rename or link (see [`SourceLink`]).
#[cfg(any(unix, windows))]
pub(crate) fn source_link_target(path: &Path) -> FsResult<Option<PathBuf>> {
  let Some((dir, leaf)) = open_parent_verified(path)? else {
    return Ok(None);
  };
  Ok(link_at(&dir, leaf)?)
}

/// Whether `path` leads to a folder now (following symlinks and junctions).
#[cfg(any(unix, windows))]
pub(crate) fn is_folder(path: &Path) -> bool {
  fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Where `path` leads now: its longest existing part resolved, the rest
/// joined as written (as a permission check resolves a path). Windows:
/// without the `\\?\` `canonicalize` gives, where the path can do without.
#[cfg(any(unix, windows))]
pub(crate) fn resolve_now(path: &Path) -> PathBuf {
  let mut rest = Vec::new();
  let mut base = path;
  loop {
    if let Ok(real) = fs::canonicalize(base) {
      #[cfg(windows)]
      let real = deno_path_util::strip_unc_prefix(real);
      return rest.iter().rev().fold(real, |path, name| path.join(name));
    }
    match (base.parent(), base.file_name()) {
      (Some(parent), Some(name)) => {
        rest.push(name);
        base = parent;
      }
      _ => return path.to_path_buf(),
    }
  }
}

/// Makes the checked path `path` a symlink to `target` (data, not
/// resolved here) by its name in its folder (see
/// [`open_parent_verified`]).
#[cfg(unix)]
pub(crate) fn symlink(target: &Path, path: &Path) -> FsResult<()> {
  let Some((dir, leaf)) = open_parent_verified(path)? else {
    return Ok(std::os::unix::fs::symlink(target, path)?);
  };
  nix::unistd::symlinkat(target, &dir, leaf).map_err(io::Error::from)?;
  Ok(())
}

/// Truncates the file at the checked path `path` to `len`, opened by its
/// name in its folder (see [`open_parent_verified`]) to write, and not
/// followed if it is a symlink (`ELOOP`, as before).
#[cfg(unix)]
pub(crate) fn truncate(path: &Path, len: u64) -> FsResult<()> {
  use nix::fcntl::OFlag;

  let Some((dir, leaf)) = open_parent_verified(path)? else {
    return crate::std_fs::truncate(path, len);
  };
  let flags = OFlag::O_WRONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
  let fd = nix::fcntl::openat(&dir, leaf, flags, nix::sys::stat::Mode::empty())
    .map_err(io::Error::from)?;
  fs::File::from(fd).set_len(len)?;
  Ok(())
}

/// Runs `call` with the folder of the checked path `path` (resolved
/// whole), opened as [`open_parent_verified`] opens it, its last component
/// and `AT_SYMLINK_NOFOLLOW`. A symlink there (dangling, as the check
/// resolved `path`, or swapped in) isn't found, as before; one swapped in
/// after that look is acted on itself, not followed. For chmod, chown and
/// utime, which follow a symlink. (Not `AT_SYMLINK_NOFOLLOW_ANY`, which
/// `fchmodat` and `utimensat` take from macOS 13 and `fchownat` from
/// macOS 26.)
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn at_resolved(
  path: &Path,
  call: impl FnOnce(libc::c_int, &std::ffi::CStr, libc::c_int) -> libc::c_int,
) -> FsResult<()> {
  use std::os::fd::AsRawFd;
  use std::os::unix::ffi::OsStrExt;

  let c_string = |name: &OsStr| {
    std::ffi::CString::new(name.as_bytes())
      .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))
  };
  let result = match open_parent_verified(path)? {
    Some((dir, leaf)) => {
      let stat = nix::sys::stat::fstatat(
        &dir,
        leaf,
        nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
      )
      .map_err(io::Error::from)?;
      if stat.st_mode & libc::S_IFMT == libc::S_IFLNK {
        return Err(io::Error::from_raw_os_error(libc::ENOENT).into());
      }
      call(dir.as_raw_fd(), &c_string(leaf)?, libc::AT_SYMLINK_NOFOLLOW)
    }
    // `/`: no symlink on it.
    None => call(libc::AT_FDCWD, &c_string(path.as_os_str())?, 0),
  };
  if result != 0 {
    return Err(io::Error::last_os_error().into());
  }
  Ok(())
}

/// The file at the checked path `path` (resolved whole), opened as
/// [`lstat`] opens it; a symlink as its last component (dangling, or
/// swapped in) isn't found. For chmod, chown and utime, which follow a
/// symlink.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_resolved(path: &Path) -> FsResult<fs::File> {
  let file = open_path(path)?;
  if file.metadata()?.is_symlink() {
    return Err(io::Error::from_raw_os_error(libc::ENOENT).into());
  }
  Ok(file)
}

/// A path that reaches `file`, opened by the checked path `path`, without
/// resolving `path` again (`/proc/self/fd/N`); `path` itself where `/proc`
/// isn't mounted (not verified then, see the module docs).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn fd_path(file: &fs::File, path: &Path) -> PathBuf {
  use std::os::fd::AsRawFd;
  if proc_fd_available() {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
  } else {
    path.to_path_buf()
  }
}

/// Sets the mode of the file at the checked path `path` (resolved whole),
/// with no symlink on its path.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn chmod(path: &Path, mode: u32) -> FsResult<()> {
  at_resolved(path, |dir, name, flags| {
    // SAFETY: `name` is a valid C string for the duration of the call.
    unsafe { libc::fchmodat(dir, name.as_ptr(), mode as libc::mode_t, flags) }
  })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn chmod(path: &Path, mode: u32) -> FsResult<()> {
  use std::os::unix::fs::PermissionsExt;
  let file = open_resolved(path)?;
  let permissions = fs::Permissions::from_mode(mode);
  Ok(fs::set_permissions(fd_path(&file, path), permissions)?)
}

/// Sets the owner and group of the file at the checked path `path`
/// (resolved whole), with no symlink on its path; `None` leaves one as it
/// is.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn chown(
  path: &Path,
  uid: Option<u32>,
  gid: Option<u32>,
) -> FsResult<()> {
  // -1 leaves it as it is.
  let uid = uid.unwrap_or(libc::uid_t::MAX);
  let gid = gid.unwrap_or(libc::gid_t::MAX);
  at_resolved(path, |dir, name, flags| {
    // SAFETY: `name` is a valid C string for the duration of the call.
    unsafe { libc::fchownat(dir, name.as_ptr(), uid, gid, flags) }
  })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn chown(
  path: &Path,
  uid: Option<u32>,
  gid: Option<u32>,
) -> FsResult<()> {
  let file = open_resolved(path)?;
  nix::unistd::fchownat(
    &file,
    "",
    uid.map(nix::unistd::Uid::from_raw),
    gid.map(nix::unistd::Gid::from_raw),
    nix::fcntl::AtFlags::AT_EMPTY_PATH,
  )
  .map_err(io::Error::from)?;
  Ok(())
}

/// Sets the access and modification times of the file at the checked path
/// `path` (resolved whole), with no symlink on its path.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn utime(
  path: &Path,
  atime: filetime::FileTime,
  mtime: filetime::FileTime,
) -> FsResult<()> {
  let timespec = |time: filetime::FileTime| libc::timespec {
    tv_sec: time.unix_seconds() as libc::time_t,
    tv_nsec: time.nanoseconds() as libc::c_long,
  };
  let times = [timespec(atime), timespec(mtime)];
  at_resolved(path, |dir, name, flags| {
    // SAFETY: `name` is a valid C string and `times` two timespecs, both
    // for the duration of the call.
    unsafe { libc::utimensat(dir, name.as_ptr(), times.as_ptr(), flags) }
  })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn utime(
  path: &Path,
  atime: filetime::FileTime,
  mtime: filetime::FileTime,
) -> FsResult<()> {
  let file = open_resolved(path)?;
  Ok(filetime::set_file_times(
    fd_path(&file, path),
    atime,
    mtime,
  )?)
}

/// Clones `from` to the checked path `to`, by its name in its folder (see
/// [`open_parent_verified`]; a move is [`FsError::DestinationMoved`]),
/// replacing what is there, but a symlink (dangling, as the check resolved
/// `to`, or swapped in), which isn't found, as for a smaller copy. The
/// clone gets `mode`, the one the copy checked (a clone takes the
/// source's mode as it is then). False where it can't be cloned (another
/// volume, not APFS).
#[cfg(target_os = "macos")]
pub(crate) fn clone_file(
  from: &fs::File,
  to: &Path,
  mode: u32,
) -> FsResult<bool> {
  use std::os::fd::AsRawFd;
  use std::os::unix::ffi::OsStrExt;

  let Some((dir, leaf)) = open_parent_verified(to).map_err(as_destination)?
  else {
    return Ok(false);
  };
  if nix::sys::stat::fstatat(
    &dir,
    leaf,
    nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
  )
  .is_ok_and(|stat| stat.st_mode & libc::S_IFMT == libc::S_IFLNK)
  {
    return Err(io::Error::from_raw_os_error(libc::ENOENT).into());
  }
  let leaf = std::ffi::CString::new(leaf.as_bytes())
    .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
  // SAFETY: `dir` and `from` are open, and `leaf` is a valid C string, for
  // the duration of the calls.
  unsafe {
    // Try unlink. If it fails, we are going to try fclonefileat() anyway.
    let _ = libc::unlinkat(dir.as_raw_fd(), leaf.as_ptr(), 0);
    if libc::fclonefileat(from.as_raw_fd(), dir.as_raw_fd(), leaf.as_ptr(), 0)
      != 0
    {
      return Ok(false);
    }
    // Not following a symlink swapped in since (that one's own mode is set
    // then).
    if libc::fchmodat(
      dir.as_raw_fd(),
      leaf.as_ptr(),
      mode as libc::mode_t,
      libc::AT_SYMLINK_NOFOLLOW,
    ) != 0
    {
      return Err(io::Error::last_os_error().into());
    }
  }
  Ok(true)
}

/// Windows: how [`open_at`] shares what it opens, as std shares a file.
#[cfg(windows)]
const SHARE_ALL: u32 = windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ
  | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE
  | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;

/// Windows: opens or creates (`disposition`, an `NtCreateFile` one) `leaf`,
/// a name in the folder `dir`, relative to that handle (`RootDirectory`),
/// not by a path: nothing on the way to it is resolved again, and it is in
/// that folder whatever the folder's path leads to since. A symlink or
/// junction as `leaf` is opened itself (`FILE_OPEN_REPARSE_POINT`). The
/// handle is synchronous, as std's are. Unlike a Win32 path, `leaf` is
/// taken as it is: a device name (`NUL`) is a name in the folder.
#[cfg(windows)]
fn open_at(
  dir: &fs::File,
  leaf: &OsStr,
  access: u32,
  share: u32,
  disposition: u32,
  options: u32,
) -> io::Result<fs::File> {
  use std::os::windows::ffi::OsStrExt;
  use std::os::windows::io::AsRawHandle;
  use std::os::windows::io::FromRawHandle;

  use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN_REPARSE_POINT;
  use windows_sys::Wdk::Storage::FileSystem::FILE_SYNCHRONOUS_IO_NONALERT;
  use windows_sys::Wdk::Storage::FileSystem::NtCreateFile;
  use windows_sys::Win32::Foundation::ERROR_FILENAME_EXCED_RANGE;
  use windows_sys::Win32::Foundation::UNICODE_STRING;
  use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
  use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
  use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;
  use windows_sys::Win32::System::Kernel::OBJ_CASE_INSENSITIVE;

  let mut name = leaf.encode_wide().collect::<Vec<u16>>();
  let bytes = u16::try_from(name.len() * 2).map_err(|_| {
    io::Error::from_raw_os_error(ERROR_FILENAME_EXCED_RANGE as i32)
  })?;
  let name = UNICODE_STRING {
    Length: bytes,
    MaximumLength: bytes,
    Buffer: name.as_mut_ptr(),
  };
  // Case-insensitive, as Win32 opens a path.
  let attributes = OBJECT_ATTRIBUTES {
    Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
    RootDirectory: dir.as_raw_handle() as _,
    ObjectName: &name,
    Attributes: OBJ_CASE_INSENSITIVE as u32,
    SecurityDescriptor: std::ptr::null(),
    SecurityQualityOfService: std::ptr::null(),
  };
  let mut handle = std::ptr::null_mut();
  // SAFETY: all zeroes is a valid IO_STATUS_BLOCK.
  let mut status_block: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
  // SAFETY: `attributes` and the name it points to, `dir`, `handle` and
  // `status_block` live for the duration of the call; no extended
  // attributes are passed.
  let status = unsafe {
    NtCreateFile(
      &mut handle,
      access | SYNCHRONIZE,
      &attributes,
      &mut status_block,
      std::ptr::null(),
      FILE_ATTRIBUTE_NORMAL,
      share,
      disposition,
      options | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
      std::ptr::null(),
      0,
    )
  };
  nt_result(status)?;
  // SAFETY: the call succeeded, so `handle` is an open handle owned here.
  Ok(unsafe { fs::File::from_raw_handle(handle as _) })
}

/// Windows: an `NTSTATUS` as the Win32 error it stands for.
#[cfg(windows)]
fn nt_result(
  status: windows_sys::Win32::Foundation::NTSTATUS,
) -> io::Result<()> {
  use windows_sys::Win32::Foundation::RtlNtStatusToDosError;

  if status >= 0 {
    return Ok(());
  }
  // SAFETY: a pure conversion.
  let code = unsafe { RtlNtStatusToDosError(status) };
  Err(io::Error::from_raw_os_error(code as i32))
}

/// Windows: the folder holding the checked path `path`, held where it was
/// checked (see [`open_parent_verified`]), with `path`'s last component,
/// for acting on that name relative to the folder (see [`open_at`]). A
/// missing folder, or a file where it should be, is
/// `ERROR_PATH_NOT_FOUND`, as Win32 reports a path through either.
#[cfg(windows)]
fn open_parent_folder(path: &Path) -> FsResult<Option<(fs::File, &OsStr)>> {
  use windows_sys::Win32::Foundation::ERROR_PATH_NOT_FOUND;

  let not_found =
    || FsError::Io(io::Error::from_raw_os_error(ERROR_PATH_NOT_FOUND as i32));
  let found = match open_parent_verified(path) {
    Err(FsError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
      return Err(not_found());
    }
    found => found?,
  };
  if let Some((dir, _)) = &found
    && !dir.metadata()?.is_dir()
  {
    return Err(not_found());
  }
  Ok(found)
}

/// Windows: `leaf` in the folder `dir` (see [`open_parent_folder`]) itself,
/// opened with `access` (see [`open_at`]), once it is at the checked path
/// `path`: its long on-disk name must be the one asked for, so a short
/// (8.3) name or a case variant of a name is [`FsError::Moved`] to the
/// name it has, and the recheck matches deny rules there (as for lstat).
#[cfg(windows)]
fn open_leaf_at(
  dir: &fs::File,
  leaf: &OsStr,
  path: &Path,
  access: u32,
) -> FsResult<fs::File> {
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN;

  verified(open_at(dir, leaf, access, SHARE_ALL, FILE_OPEN, 0)?, path)
}

/// Windows: as [`open_leaf_at`], for chmod and utime, which follow a
/// symlink: the check resolved `path` whole, so a symlink or junction there
/// (dangling, or swapped in) isn't found, as on Unix.
#[cfg(windows)]
fn open_resolved_at(
  dir: &fs::File,
  leaf: &OsStr,
  path: &Path,
  access: u32,
) -> FsResult<fs::File> {
  use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;

  let file = open_leaf_at(dir, leaf, path, access)?;
  if file.metadata()?.file_type().is_symlink() {
    return Err(
      io::Error::from_raw_os_error(ERROR_FILE_NOT_FOUND as i32).into(),
    );
  }
  Ok(file)
}

/// Windows: refuses (`ERROR_INVALID_NAME`) to make the checked path
/// `path` where Win32 takes its last component for a device (see
/// [`is_device_name`]): a create relative to a handle (see [`open_at`])
/// would make an entry named so, which Win32 tools can't remove. Existing
/// entries named so can still be opened (and removed).
#[cfg(windows)]
fn refuse_device_name(path: &Path) -> io::Result<()> {
  use windows_sys::Win32::Foundation::ERROR_INVALID_NAME;

  if is_device_name(path) {
    return Err(io::Error::from_raw_os_error(ERROR_INVALID_NAME as i32));
  }
  Ok(())
}

/// Windows: whether Win32 takes `path`'s last component for a device
/// (`NUL`, `CON`, `COM1`; before Windows 11 also `NUL.txt`): its full path
/// (`GetFullPathNameW`, by the running system's rules) is `\\.\` and the
/// device name.
#[cfg(windows)]
fn is_device_name(path: &Path) -> bool {
  use std::os::windows::ffi::OsStrExt;

  use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;

  // A verbatim path is never rewritten: ask for its plain form.
  let path = deno_path_util::strip_unc_prefix(path.to_path_buf());
  let wide = path
    .as_os_str()
    .encode_wide()
    .chain([0])
    .collect::<Vec<u16>>();
  let mut buf = vec![0u16; wide.len() + 16];
  loop {
    // SAFETY: `wide` is NUL-terminated and `buf` writable for its length.
    let len = unsafe {
      GetFullPathNameW(
        wide.as_ptr(),
        buf.len() as u32,
        buf.as_mut_ptr(),
        std::ptr::null_mut(),
      )
    } as usize;
    if len == 0 {
      return false;
    }
    if len < buf.len() {
      let device = [b'\\', b'\\', b'.', b'\\'].map(u16::from);
      return buf[..len].starts_with(&device);
    }
    // Too small: `len` is the size needed, with the NUL.
    buf.resize(len, 0);
  }
}

/// Windows: makes the folder at the checked path `path` (its folder
/// resolved, its last component as asked for) relative to its folder (see
/// [`open_parent_folder`] and [`open_at`]); with `recursive`, the missing
/// folders on the way too, each relative to the one before it (see
/// [`mkdir_all`]), and an existing folder at `path` is fine.
#[cfg(windows)]
pub(crate) fn mkdir(path: &Path, recursive: bool) -> FsResult<()> {
  use windows_sys::Wdk::Storage::FileSystem::FILE_CREATE;
  use windows_sys::Wdk::Storage::FileSystem::FILE_DIRECTORY_FILE;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

  let found = if recursive {
    open_parent_making(path)?
  } else {
    open_parent_folder(path)?
  };
  let Some((dir, leaf)) = found else {
    return crate::std_fs::mkdir(path, recursive, None);
  };
  refuse_device_name(path)?;
  let made = open_at(
    &dir,
    leaf,
    FILE_READ_ATTRIBUTES,
    SHARE_ALL,
    FILE_CREATE,
    FILE_DIRECTORY_FILE,
  );
  match made {
    // As `create_dir_all`, a folder there already is fine, a link to one
    // too (nothing is made there).
    Err(err)
      if recursive
        && err.kind() == io::ErrorKind::AlreadyExists
        && fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) =>
    {
      Ok(())
    }
    result => Ok(result.map(drop)?),
  }
}

/// Windows: the folder at `path` (where it was checked), held as
/// [`open_pinned_dir`] holds one, made where it and its parents are
/// missing: each is made or opened relative to the one before it (see
/// [`open_at`]), itself, so a symlink, a junction or a file there fails
/// (with `AlreadyExists`, as `create_dir_all` fails for what isn't a
/// folder). Unix opens a folder made this way without following a
/// symlink there; Windows opens the link itself and refuses it.
#[cfg(windows)]
fn mkdir_all(path: &Path) -> FsResult<fs::File> {
  use std::os::windows::fs::MetadataExt;

  use windows_sys::Wdk::Storage::FileSystem::FILE_DIRECTORY_FILE;
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN_IF;
  use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
  use windows_sys::Win32::Foundation::ERROR_DIRECTORY;
  use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
  use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
  use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE;
  use windows_sys::Win32::Storage::FileSystem::FILE_TRAVERSE;

  let Some((dir, leaf)) = open_parent_making(path)? else {
    return verified(open_pinned_dir(path)?, path);
  };
  refuse_device_name(path)?;
  let exists = || io::Error::from_raw_os_error(ERROR_ALREADY_EXISTS as i32);
  let held = open_at(
    &dir,
    leaf,
    FILE_TRAVERSE | FILE_READ_ATTRIBUTES,
    FILE_SHARE_READ | FILE_SHARE_WRITE,
    FILE_OPEN_IF,
    FILE_DIRECTORY_FILE,
  )
  .map_err(|err| match err.raw_os_error() {
    Some(code) if code == ERROR_DIRECTORY as i32 => exists(),
    _ => err,
  })?;
  if held.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
    return Err(exists().into());
  }
  Ok(held)
}

/// Windows: [`open_parent_folder`], making the folder where it is missing,
/// with its missing parents, as [`mkdir_all`] makes them.
#[cfg(windows)]
fn open_parent_making(path: &Path) -> FsResult<Option<(fs::File, &OsStr)>> {
  match open_parent_folder(path) {
    Err(FsError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
      // Has a parent: its folder is missing.
      let (Some(parent), Some(leaf)) = (path.parent(), path.file_name()) else {
        return Err(err.into());
      };
      Ok(Some((mkdir_all(parent).map_err(moved_with(leaf))?, leaf)))
    }
    found => found,
  }
}

/// Windows: removes what is at the checked path `path` (its folder
/// resolved, its last component as asked for), opened itself relative to
/// its folder (see [`open_leaf_at`]): a folder (with `recursive`, and all
/// it holds, never following a symlink or junction in it), or anything
/// else, a symlink or junction itself, through that handle.
#[cfg(windows)]
pub(crate) fn remove(path: &Path, recursive: bool) -> FsResult<()> {
  use windows_sys::Win32::Storage::FileSystem::DELETE;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

  let Some((dir, leaf)) = open_parent_folder(path)? else {
    return crate::std_fs::remove(path, recursive);
  };
  let file = open_leaf_at(&dir, leaf, path, DELETE | FILE_READ_ATTRIBUTES)?;
  // A junction or a directory symlink isn't a folder here (std's
  // `is_dir`), so it is removed itself.
  if recursive && file.metadata()?.is_dir() {
    return Ok(remove_tree(&file)?);
  }
  Ok(delete_by_handle(&file, false)?)
}

/// Windows: removes the folder `dir` (opened itself, see [`open_leaf_at`])
/// and all it holds, walking from its handle, as std's `remove_dir_all`
/// walks from the handle it opens by path (and cap-std's Windows backend
/// by path too): each entry is opened relative to its folder's handle,
/// itself (a symlink or junction is removed, never followed), and deleted
/// through that handle, read-only or not, as std deletes it. The folders
/// on the way are a stack of handles, not a recursion; a folder is listed
/// again from its start once a folder in it is gone.
#[cfg(windows)]
fn remove_tree(dir: &fs::File) -> io::Result<()> {
  use std::os::windows::ffi::OsStringExt;

  use windows_sys::Wdk::Storage::FileSystem::FILE_DIRECTORY_FILE;
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN;
  use windows_sys::Win32::Storage::FileSystem::DELETE;
  use windows_sys::Win32::Storage::FileSystem::FILE_LIST_DIRECTORY;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

  let open_folder = |parent: &fs::File, name: &OsStr| {
    let access = DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES;
    open_at(
      parent,
      name,
      access,
      SHARE_ALL,
      FILE_OPEN,
      FILE_DIRECTORY_FILE,
    )
  };
  let skip_gone = |result: io::Result<fs::File>| match result {
    Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
    result => result.map(Some),
  };
  // `dir` itself again (an empty name), with the right to list it.
  let mut folders = vec![open_folder(dir, OsStr::new(""))?];
  while let Some(folder) = folders.pop() {
    let mut inner = None;
    // A new handle for each listing, so it starts from the first entry.
    let mut entries = DirEntries::of(open_folder(&folder, OsStr::new(""))?);
    while let Some(entry) = entries.next_raw() {
      let entry = entry?;
      let name = std::ffi::OsString::from_wide(&entry.name);
      if entry.is_folder && !entry.is_symlink {
        if let Some(found) = skip_gone(open_folder(&folder, &name))? {
          inner = Some(found);
          break;
        }
        continue;
      }
      let access = DELETE | FILE_READ_ATTRIBUTES;
      let opened = open_at(&folder, &name, access, SHARE_ALL, FILE_OPEN, 0);
      if let Some(file) = skip_gone(opened)? {
        delete_by_handle(&file, true)?;
      }
    }
    drop(entries);
    if let Some(inner) = inner {
      folders.push(folder);
      folders.push(inner);
      continue;
    }
    delete_by_handle(&folder, true)?;
  }
  Ok(())
}

/// Windows: deletes `file`, opened with `DELETE`, as `DeleteFileW` and
/// `RemoveDirectoryW` do: with POSIX semantics (the name goes at once)
/// where the file system has them, else when the last handle closes. A
/// read-only file is refused, as before, unless `ignore_read_only` (as
/// std's `remove_dir_all` deletes, where POSIX semantics allow); a folder
/// only empty.
#[cfg(windows)]
fn delete_by_handle(file: &fs::File, ignore_read_only: bool) -> io::Result<()> {
  use windows_sys::Win32::Foundation::ERROR_INVALID_FUNCTION;
  use windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER;
  use windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED;
  use windows_sys::Win32::Storage::FileSystem::FILE_DISPOSITION_FLAG_DELETE;
  use windows_sys::Win32::Storage::FileSystem::FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE;
  use windows_sys::Win32::Storage::FileSystem::FILE_DISPOSITION_FLAG_POSIX_SEMANTICS;
  use windows_sys::Win32::Storage::FileSystem::FILE_DISPOSITION_INFO;
  use windows_sys::Win32::Storage::FileSystem::FILE_DISPOSITION_INFO_EX;
  use windows_sys::Win32::Storage::FileSystem::FileDispositionInfo;
  use windows_sys::Win32::Storage::FileSystem::FileDispositionInfoEx;

  let read_only = if ignore_read_only {
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE
  } else {
    0
  };
  let posix = FILE_DISPOSITION_INFO_EX {
    Flags: FILE_DISPOSITION_FLAG_DELETE
      | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
      | read_only,
  };
  match set_file_info(file, FileDispositionInfoEx, &posix) {
    // As std's `remove_dir_all`: file systems without POSIX semantics
    // (FAT) and Windows before 10 1607.
    Err(err)
      if matches!(
        err.raw_os_error().map(|code| code as u32),
        Some(
          ERROR_INVALID_PARAMETER
            | ERROR_NOT_SUPPORTED
            | ERROR_INVALID_FUNCTION
        )
      ) =>
    {
      set_file_info(
        file,
        FileDispositionInfo,
        &FILE_DISPOSITION_INFO { DeleteFile: 1 },
      )
    }
    result => result,
  }
}

/// Windows: `SetFileInformationByHandle` of `file` with `info`, of `class`.
#[cfg(windows)]
fn set_file_info<T>(
  file: &fs::File,
  class: windows_sys::Win32::Storage::FileSystem::FILE_INFO_BY_HANDLE_CLASS,
  info: &T,
) -> io::Result<()> {
  use std::os::windows::io::AsRawHandle;

  use windows_sys::Win32::Storage::FileSystem::SetFileInformationByHandle;

  // SAFETY: `file` is open and `info` readable for its size, for the
  // duration of the call.
  let ok = unsafe {
    SetFileInformationByHandle(
      file.as_raw_handle() as _,
      class,
      (info as *const T).cast(),
      std::mem::size_of::<T>() as u32,
    )
  };
  if ok == 0 {
    return Err(io::Error::last_os_error());
  }
  Ok(())
}

/// Windows: gives `file` the attributes `attributes` (those that can be
/// set, as `SetFileAttributesW` sets them) and, where given, the
/// modification time `modified` (a `FILETIME`), leaving its other times.
#[cfg(windows)]
pub(crate) fn set_basic_info(
  file: &fs::File,
  attributes: u32,
  modified: Option<u64>,
) -> io::Result<()> {
  use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
  use windows_sys::Win32::Storage::FileSystem::FILE_BASIC_INFO;
  use windows_sys::Win32::Storage::FileSystem::FileBasicInfo;

  // From winnt.h; FILE_BASIC_INFO takes 0 as "leave as is".
  const FILE_ATTRIBUTE_VALID_SET_FLAGS: u32 = 0x31a7;
  let attributes = match attributes & FILE_ATTRIBUTE_VALID_SET_FLAGS {
    0 => FILE_ATTRIBUTE_NORMAL,
    attributes => attributes,
  };
  let info = FILE_BASIC_INFO {
    CreationTime: 0,
    LastAccessTime: 0,
    LastWriteTime: modified.map_or(0, |time| time as i64),
    ChangeTime: 0,
    FileAttributes: attributes,
  };
  set_file_info(file, FileBasicInfo, &info)
}

/// Windows: refuses to copy a file encrypted with EFS (`attributes`, the
/// source's): a copy by handle would write it decrypted, where CopyFileExW
/// encrypts the copy (or fails).
#[cfg(windows)]
pub(crate) fn refuse_encrypted(attributes: u32) -> io::Result<()> {
  use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ENCRYPTED;

  if attributes & FILE_ATTRIBUTE_ENCRYPTED != 0 {
    return Err(io::Error::new(
      io::ErrorKind::Unsupported,
      "the source is encrypted (EFS): copying it would write it unencrypted",
    ));
  }
  Ok(())
}

/// Windows: refuses a copy's destination `to`, opened without truncating,
/// that is the source `from` itself (a hard link, or a path changed since
/// the paths were compared), which truncating would empty, or a folder,
/// which a write opens on Windows (access denied, as before).
#[cfg(windows)]
pub(crate) fn check_copy_target(
  from: &fs::File,
  to: &fs::File,
) -> io::Result<()> {
  use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

  if file_id(from).is_some_and(|id| file_id(to) == Some(id)) {
    return Err(io::Error::new(
      io::ErrorKind::InvalidInput,
      "Source and destination paths refer to the same file",
    ));
  }
  if to.metadata()?.is_dir() {
    return Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32));
  }
  Ok(())
}

/// Windows: copies the named data streams of the file `from` (such as
/// `Zone.Identifier`, the Mark of the Web) to the file `to`, each opened
/// and made relative to those handles (see [`open_at`]), as CopyFileExW
/// copies them. A stream `to` already has and `from` hasn't is kept. A
/// file system without named streams (FAT) has none to copy, and takes
/// none: the copy goes on without them, as CopyFileExW's does.
#[cfg(windows)]
pub(crate) fn copy_streams(from: &fs::File, to: &fs::File) -> io::Result<()> {
  use windows_sys::Wdk::Storage::FileSystem::FILE_NON_DIRECTORY_FILE;
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN;
  use windows_sys::Wdk::Storage::FileSystem::FILE_OVERWRITE_IF;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_DATA;
  use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_DATA;

  for name in named_streams(from)? {
    let mut stream = open_at(
      from,
      &name,
      FILE_READ_DATA,
      SHARE_ALL,
      FILE_OPEN,
      FILE_NON_DIRECTORY_FILE,
    )?;
    let copy = open_at(
      to,
      &name,
      FILE_WRITE_DATA,
      SHARE_ALL,
      FILE_OVERWRITE_IF,
      FILE_NON_DIRECTORY_FILE,
    );
    let mut copy = match copy {
      Err(err) if no_streams(&err) => return Ok(()),
      copy => copy?,
    };
    io::copy(&mut stream, &mut copy)?;
  }
  Ok(())
}

/// Windows: whether `err` says the file system has no named streams.
#[cfg(windows)]
fn no_streams(err: &io::Error) -> bool {
  use windows_sys::Win32::Foundation::ERROR_INVALID_FUNCTION;
  use windows_sys::Win32::Foundation::ERROR_INVALID_NAME;
  use windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER;
  use windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED;

  matches!(
    err.raw_os_error().map(|code| code as u32),
    Some(
      ERROR_INVALID_FUNCTION
        | ERROR_INVALID_NAME
        | ERROR_INVALID_PARAMETER
        | ERROR_NOT_SUPPORTED
    )
  )
}

/// Windows: the names (`:name:$DATA`) of the named data streams of `file`,
/// read through its handle (`FileStreamInfo`), without the file's own
/// (`::$DATA`).
#[cfg(windows)]
fn named_streams(file: &fs::File) -> io::Result<Vec<std::ffi::OsString>> {
  use std::os::windows::ffi::OsStringExt;
  use std::os::windows::io::AsRawHandle;

  use windows_sys::Win32::Foundation::ERROR_HANDLE_EOF;
  use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
  use windows_sys::Win32::Storage::FileSystem::FILE_STREAM_INFO;
  use windows_sys::Win32::Storage::FileSystem::FileStreamInfo;
  use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandleEx;

  // u64s: aligned for the records.
  let mut buf = vec![0u64; 8 * 1024];
  loop {
    // SAFETY: `file` is open and `buf` writable for its length in bytes,
    // for the duration of the call.
    let ok = unsafe {
      GetFileInformationByHandleEx(
        file.as_raw_handle() as _,
        FileStreamInfo,
        buf.as_mut_ptr().cast(),
        (buf.len() * 8) as u32,
      )
    };
    if ok != 0 {
      break;
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error().map(|code| code as u32) {
      Some(ERROR_MORE_DATA) if buf.len() < 8 * 1024 * 1024 => {
        buf.resize(buf.len() * 2, 0);
      }
      // No streams at all.
      Some(ERROR_HANDLE_EOF) => return Ok(Vec::new()),
      _ if no_streams(&err) => return Ok(Vec::new()),
      _ => return Err(err),
    }
  }
  let bytes = buf
    .iter()
    .flat_map(|word| word.to_le_bytes())
    .collect::<Vec<u8>>();
  let field = |at: usize| {
    bytes
      .get(at..at + 4)
      .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
      .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
  };
  let name_at = std::mem::offset_of!(FILE_STREAM_INFO, StreamName);
  let own = "::$DATA".encode_utf16().collect::<Vec<u16>>();
  let mut names = Vec::new();
  let mut at = 0;
  loop {
    let len =
      field(at + std::mem::offset_of!(FILE_STREAM_INFO, StreamNameLength))?;
    let name = bytes
      .get(at + name_at..at + name_at + len)
      .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?
      .chunks_exact(2)
      .map(|b| u16::from_le_bytes([b[0], b[1]]))
      .collect::<Vec<u16>>();
    if !name.is_empty() && name != own {
      names.push(std::ffi::OsString::from_wide(&name));
    }
    match field(at + std::mem::offset_of!(FILE_STREAM_INFO, NextEntryOffset))? {
      0 => return Ok(names),
      next => at += next,
    }
  }
}

/// Windows: renames the checked path `from` to the checked path `to`: the
/// file at `from`, opened itself relative to its folder (see
/// [`open_leaf_at`]), is renamed through its handle to `to`'s name
/// relative to `to`'s folder (see [`set_name_info`]), both folders held
/// where they were checked. What is at `to` is replaced, so its long name
/// must be the one asked for ([`FsError::DestinationMoved`] otherwise),
/// unless it is the file renamed (a change of case). The file renamed
/// must be what `source` says (see [`check_source_of`]): it is looked at
/// through the handle the rename acts on, holding [`move_turn`].
#[cfg(windows)]
pub(crate) fn rename(
  from: &Path,
  to: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  use windows_sys::Win32::Storage::FileSystem::DELETE;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

  let Some(((from_dir, from_leaf), (to_dir, to_leaf))) =
    open_parents_verified(from, to)?
  else {
    return Ok(fs::rename(from, to)?);
  };
  refuse_device_name(to)?;
  let _turn = move_turn(source);
  let file =
    open_leaf_at(&from_dir, from_leaf, from, DELETE | FILE_READ_ATTRIBUTES)?;
  check_source_of(&file, from, source)?;
  #[cfg(test)]
  before_act(from);
  match open_leaf_at(&to_dir, to_leaf, to, FILE_READ_ATTRIBUTES) {
    Ok(_) => {}
    Err(FsError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {}
    Err(FsError::Moved(real)) if same_file(&file, &real) => {}
    Err(err) => return Err(as_destination(err)),
  }
  Ok(rename_at(&file, &to_dir, to_leaf)?)
}

/// Windows: the target of the symlink or junction at `leaf` in the folder
/// `dir`, as stored in it (as `std::fs::read_link` gives it: see
/// [`reparse_target`]), read from `leaf` opened itself relative to that
/// handle (see [`open_at`]); `None` for what is neither.
#[cfg(windows)]
pub(crate) fn link_at(
  dir: &fs::File,
  leaf: &OsStr,
) -> io::Result<Option<PathBuf>> {
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

  let file = open_at(dir, leaf, FILE_READ_ATTRIBUTES, SHARE_ALL, FILE_OPEN, 0)?;
  if !file.metadata()?.file_type().is_symlink() {
    return Ok(None);
  }
  reparse_target(&file).map(Some)
}

/// Windows: as on Unix, whether what is at `leaf` in `dir`, the folder of
/// the checked path `from`, is what `source` says, opened itself relative
/// to that handle (see [`check_source_of`]). For a rename through an
/// `Ende.Root`, which acts by the name.
#[cfg(windows)]
pub(crate) fn check_source(
  dir: &fs::File,
  leaf: &OsStr,
  from: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  use windows_sys::Wdk::Storage::FileSystem::FILE_OPEN;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

  if *source == SourceLink::Any {
    return Ok(());
  }
  let file = open_at(dir, leaf, FILE_READ_ATTRIBUTES, SHARE_ALL, FILE_OPEN, 0)?;
  check_source_of(&file, from, source)
}

/// Windows: whether `file`, opened itself (a symlink or junction isn't
/// followed), the source of a rename or link of the checked path `from`,
/// is what `source` says, as the Unix `check_source` asks it of an entry;
/// [`FsError::Moved`] to `from` otherwise. A junction is a symlink here,
/// as std's `is_symlink` counts one (a name surrogate), and not a folder.
/// Run holding [`move_turn`] until the op has acted.
#[cfg(windows)]
fn check_source_of(
  file: &fs::File,
  from: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  if *source == SourceLink::Any {
    return Ok(());
  }
  let kind = file.metadata()?.file_type();
  let same = match source {
    SourceLink::Any => true,
    SourceLink::NotALink => !kind.is_symlink(),
    SourceLink::File => !kind.is_symlink() && !kind.is_dir(),
    SourceLink::Folder(seen) => kind.is_dir() && labelled_moves() == *seen,
    SourceLink::To(target) => {
      kind.is_symlink() && reparse_target(file)? == *target
    }
  };
  if same {
    Ok(())
  } else {
    Err(FsError::Moved(from.to_path_buf()))
  }
}

/// Windows: whether `path` (opened itself) is `file`.
#[cfg(windows)]
fn same_file(file: &fs::File, path: &Path) -> bool {
  let Ok(other) = crate::std_fs::open_for_stat_windows(path, true) else {
    return false;
  };
  file_id(file).is_some_and(|file| file_id(&other) == Some(file))
}

/// Windows: what tells `file` from every other file on this computer: its
/// volume's serial number and its index on that volume.
#[cfg(windows)]
pub(crate) fn file_id(file: &fs::File) -> Option<(u32, u32, u32)> {
  use std::os::windows::io::AsRawHandle;

  use windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION;
  use windows_sys::Win32::Storage::FileSystem::GetFileInformationByHandle;

  // SAFETY: all zeroes is a valid BY_HANDLE_FILE_INFORMATION.
  let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
  // SAFETY: `file` is open and `info` writable, for the call.
  let ok =
    unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
  (ok != 0).then_some((
    info.dwVolumeSerialNumber,
    info.nFileIndexHigh,
    info.nFileIndexLow,
  ))
}

/// Windows: renames `file` (opened with `DELETE`) to `leaf` in the folder
/// `dir`, replacing what is there, as `std::fs::rename` does: with
/// `MoveFileExW`'s semantics, then, where those are refused, with POSIX
/// ones (which replace an empty folder, or a file open elsewhere), keeping
/// the first error unless the second says a folder isn't empty.
#[cfg(windows)]
fn rename_at(file: &fs::File, dir: &fs::File, leaf: &OsStr) -> io::Result<()> {
  use windows_sys::Wdk::Storage::FileSystem::FILE_RENAME_POSIX_SEMANTICS;
  use windows_sys::Wdk::Storage::FileSystem::FILE_RENAME_REPLACE_IF_EXISTS;
  use windows_sys::Wdk::Storage::FileSystem::FileRenameInformation;
  use windows_sys::Wdk::Storage::FileSystem::FileRenameInformationEx;
  use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
  use windows_sys::Win32::Foundation::ERROR_DIR_NOT_EMPTY;

  let replace = FILE_RENAME_REPLACE_IF_EXISTS;
  let Err(err) = set_name_info(file, FileRenameInformation, replace, dir, leaf)
  else {
    return Ok(());
  };
  if err.raw_os_error() != Some(ERROR_ACCESS_DENIED as i32) {
    return Err(err);
  }
  let posix = replace | FILE_RENAME_POSIX_SEMANTICS;
  match set_name_info(file, FileRenameInformationEx, posix, dir, leaf) {
    Ok(()) => Ok(()),
    Err(second)
      if second.raw_os_error() == Some(ERROR_DIR_NOT_EMPTY as i32) =>
    {
      Err(second)
    }
    Err(_) => Err(err),
  }
}

/// Windows: gives `file` the name `leaf` in the folder `dir`, relative to
/// that handle (`RootDirectory`): a rename or a hard link (`class`,
/// `FileRenameInformation(Ex)` or `FileLinkInformation`, whose structures
/// are laid out alike), with `flags`.
#[cfg(windows)]
fn set_name_info(
  file: &fs::File,
  class: windows_sys::Wdk::Storage::FileSystem::FILE_INFORMATION_CLASS,
  flags: u32,
  dir: &fs::File,
  leaf: &OsStr,
) -> io::Result<()> {
  use std::os::windows::ffi::OsStrExt;
  use std::os::windows::io::AsRawHandle;

  use windows_sys::Wdk::Storage::FileSystem::FILE_RENAME_INFORMATION;
  use windows_sys::Wdk::Storage::FileSystem::FILE_RENAME_INFORMATION_0;
  use windows_sys::Wdk::Storage::FileSystem::NtSetInformationFile;
  use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

  let name = leaf.encode_wide().collect::<Vec<u16>>();
  let offset = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
  // The name, then a NUL, in a buffer aligned for the structure.
  let size = offset + (name.len() + 1) * 2;
  let mut buf = vec![0u64; size.div_ceil(8)];
  let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
  // SAFETY: `buf` is zeroed, aligned for the structure and `size` bytes
  // long, which holds the structure's fields up to `FileName` and the name
  // after them.
  unsafe {
    (&raw mut (*info).Anonymous)
      .write(FILE_RENAME_INFORMATION_0 { Flags: flags });
    (&raw mut (*info).RootDirectory).write(dir.as_raw_handle() as _);
    (&raw mut (*info).FileNameLength).write((name.len() * 2) as u32);
    (&raw mut (*info).FileName)
      .cast::<u16>()
      .copy_from_nonoverlapping(name.as_ptr(), name.len());
  }
  // SAFETY: all zeroes is a valid IO_STATUS_BLOCK.
  let mut status_block: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
  // SAFETY: `file` and `dir` are open, and `info` readable for `size`
  // bytes, for the duration of the call.
  let status = unsafe {
    NtSetInformationFile(
      file.as_raw_handle() as _,
      &mut status_block,
      info.cast(),
      size as u32,
      class,
    )
  };
  nt_result(status)
}

/// Windows: makes the checked path `to` a hard link to the checked path
/// `from`: the file at `from`, opened itself relative to its folder (see
/// [`open_leaf_at`]), gets `to`'s name relative to `to`'s folder (see
/// [`set_name_info`]), both folders held where they were checked; what is
/// at `to` is never replaced. A symlink at `from` is linked itself
/// (`FILE_OPEN_REPARSE_POINT`), as on Unix: the check judged it where it
/// lives, not where it leads. (`CreateHardLinkW` is documented to link a
/// symlink itself too, so this is likely no change; unconfirmed.) The
/// file linked must be what `source` says, as for [`rename`].
#[cfg(windows)]
pub(crate) fn link(
  from: &Path,
  to: &Path,
  source: &SourceLink,
) -> FsResult<()> {
  use windows_sys::Wdk::Storage::FileSystem::FileLinkInformation;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
  use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;

  let Some(((from_dir, from_leaf), (to_dir, to_leaf))) =
    open_parents_verified(from, to)?
  else {
    return Ok(fs::hard_link(from, to)?);
  };
  refuse_device_name(to)?;
  let _turn = move_turn(source);
  // `FILE_WRITE_ATTRIBUTES`: what NTFS asks of a file to link it.
  let access = FILE_WRITE_ATTRIBUTES | FILE_READ_ATTRIBUTES;
  let file = open_leaf_at(&from_dir, from_leaf, from, access)?;
  check_source_of(&file, from, source)?;
  #[cfg(test)]
  before_act(from);
  Ok(set_name_info(
    &file,
    FileLinkInformation,
    0,
    &to_dir,
    to_leaf,
  )?)
}

/// Windows: makes the checked path `path` a symlink (or junction, per
/// `file_type`) to `target` (data, not resolved here) by its path while
/// its folder is held where it was checked (see [`open_parent_folder`]):
/// Win32 makes links by path only. The link is then checked where it
/// landed, as a create is (see [`create_verified`]).
#[cfg(windows)]
pub(crate) fn symlink(
  target: &Path,
  path: &Path,
  file_type: Option<crate::FsFileType>,
) -> FsResult<()> {
  let Some((_dir, _)) = open_parent_folder(path)? else {
    return crate::std_fs::symlink(target, path, file_type);
  };
  crate::std_fs::symlink(target, path, file_type)?;
  verified(crate::std_fs::open_for_stat_windows(path, true)?, path)?;
  Ok(())
}

/// Windows: truncates the file at the checked path `path` to `len`,
/// opened itself relative to its folder (see [`open_leaf_at`]) to write. A
/// symlink there isn't followed (`ERROR_CANT_RESOLVE_FILENAME`, as Unix
/// gives `ELOOP`): the check judged it where it lives.
#[cfg(windows)]
pub(crate) fn truncate(path: &Path, len: u64) -> FsResult<()> {
  use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
  use windows_sys::Win32::Foundation::ERROR_CANT_RESOLVE_FILENAME;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
  use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_DATA;

  let Some((dir, leaf)) = open_parent_folder(path)? else {
    return crate::std_fs::truncate(path, len);
  };
  let file =
    open_leaf_at(&dir, leaf, path, FILE_WRITE_DATA | FILE_READ_ATTRIBUTES)?;
  let metadata = file.metadata()?;
  let refused = if metadata.file_type().is_symlink() {
    Some(ERROR_CANT_RESOLVE_FILENAME)
  } else if metadata.is_dir() {
    // As opening a folder to write fails.
    Some(ERROR_ACCESS_DENIED)
  } else {
    None
  };
  if let Some(code) = refused {
    return Err(io::Error::from_raw_os_error(code as i32).into());
  }
  file.set_len(len)?;
  Ok(())
}

/// Windows: sets or clears the read-only attribute of the file at the
/// checked path `path` (resolved whole), as `_wchmod` does by `mode`'s
/// write bit, through a handle opened relative to its folder (see
/// [`open_resolved_at`]).
#[cfg(windows)]
pub(crate) fn chmod(path: &Path, mode: i32) -> FsResult<()> {
  use std::os::windows::fs::MetadataExt;

  use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_READONLY;
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
  use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;

  // _S_IWRITE.
  const WRITE_BIT: i32 = 0o200;
  let Some((dir, leaf)) = open_parent_folder(path)? else {
    return crate::std_fs::chmod(path, mode);
  };
  let access = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;
  let file = open_resolved_at(&dir, leaf, path, access)?;
  let attributes = file.metadata()?.file_attributes();
  let attributes = if mode & WRITE_BIT != 0 {
    attributes & !FILE_ATTRIBUTE_READONLY
  } else {
    attributes | FILE_ATTRIBUTE_READONLY
  };
  Ok(set_basic_info(&file, attributes, None)?)
}

/// Windows: sets the access and modification times of the file at the
/// checked path `path` (resolved whole), through a handle opened relative
/// to its folder (see [`open_resolved_at`]) to read and write attributes
/// only, so a read-only file's times can be set (as before).
#[cfg(windows)]
pub(crate) fn utime(
  path: &Path,
  atime: filetime::FileTime,
  mtime: filetime::FileTime,
) -> FsResult<()> {
  use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
  use windows_sys::Win32::Storage::FileSystem::FILE_WRITE_ATTRIBUTES;

  let Some((dir, leaf)) = open_parent_folder(path)? else {
    return Ok(crate::std_fs::set_path_file_times(path, atime, mtime)?);
  };
  let access = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;
  let file = open_resolved_at(&dir, leaf, path, access)?;
  Ok(filetime::set_file_handle_times(
    &file,
    Some(atime),
    Some(mtime),
  )?)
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

/// As [`recheck_moved`], strictly (see
/// `PermissionsContainer::check_open_strict`): for an op that carries
/// everything inside a folder along (a recursive remove, a rename).
pub fn recheck_moved_strict(
  permissions: &PermissionsContainer,
  real: PathBuf,
  checked: &CheckedPath,
  access_kind: OpenAccessKind,
  api_name: &str,
) -> Result<CheckedPathBuf, PermissionCheckError> {
  permissions
    .check_open_strict_blind(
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

  /// What `d/hold_link/a` is: a symlink; on Windows a junction, or a
  /// directory symlink.
  #[derive(Clone, Copy, Debug)]
  enum LinkKind {
    Link,
    #[cfg(windows)]
    DirSymlink,
  }

  /// The kinds of link to swap in: on Windows a directory symlink only
  /// where this process may make one (an administrator, or developer
  /// mode).
  fn link_kinds() -> Vec<LinkKind> {
    #[cfg(windows)]
    {
      let tmp = tempfile::TempDir::new().unwrap();
      let made =
        std::os::windows::fs::symlink_dir(tmp.path(), tmp.path().join("link"))
          .is_ok();
      if made {
        return vec![LinkKind::Link, LinkKind::DirSymlink];
      }
    }
    vec![LinkKind::Link]
  }

  fn tree() -> Tree {
    tree_linked(LinkKind::Link)
  }

  fn tree_linked(kind: LinkKind) -> Tree {
    let tmp = tempfile::TempDir::new().unwrap();
    let d =
      deno_path_util::strip_unc_prefix(fs::canonicalize(tmp.path()).unwrap())
        .join("d");
    fs::create_dir_all(d.join("secret")).unwrap();
    fs::create_dir_all(d.join("x/a")).unwrap();
    fs::create_dir_all(d.join("hold_link")).unwrap();
    fs::write(d.join("secret/f"), "SECRET").unwrap();
    fs::write(d.join("x/a/f"), "public").unwrap();
    let link = d.join("hold_link").join("a");
    match kind {
      #[cfg(unix)]
      LinkKind::Link => std::os::unix::fs::symlink("../secret", link).unwrap(),
      #[cfg(windows)]
      LinkKind::Link => junction::create(d.join("secret"), &link).unwrap(),
      #[cfg(windows)]
      LinkKind::DirSymlink => {
        std::os::windows::fs::symlink_dir(d.join("secret"), link).unwrap()
      }
    }
    Tree { _tmp: tmp, d }
  }

  impl Tree {
    /// Swaps `d/x` for the folder whose `a` links into `d/secret`.
    fn swap_in_link(&self) {
      rename_retrying(&self.d.join("x"), &self.d.join("hold_real"));
      rename_retrying(&self.d.join("hold_link"), &self.d.join("x"));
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

  /// Renames `from` to `to`, retrying a while on Windows where something
  /// else (an antivirus scanner, the indexer) has a file under `from` open.
  fn rename_retrying(from: &Path, to: &Path) {
    for _ in 0..50 {
      match fs::rename(from, to) {
        Ok(()) => return,
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
        Err(err)
          if cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32)) =>
        {
          std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Err(err) => panic!("rename {}: {err}", from.display()),
      }
    }
    fs::rename(from, to).unwrap();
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
    for kind in link_kinds() {
      let t = tree_linked(kind);
      let permissions = t.permissions();
      let path = t.d.join("x/a/f");
      let checked = check(&permissions, &path).unwrap();
      assert!(checked.canonicalized());
      t.swap_in_link();
      assert!(applies(&checked));
      match open_verified(OpenOptions::read(), &checked) {
        Ok(file) => panic!("{kind:?}: opened {:?}", read_to_string(file)),
        Err(FsError::Moved(real)) => {
          assert_eq!(real, t.d.join("secret/f"), "{kind:?}");
          check(&permissions, &real).unwrap_err();
        }
        Err(FsError::Io(err)) => {
          assert_eq!(err.kind(), io::ErrorKind::NotFound, "{kind:?}")
        }
        Err(err) => panic!("{kind:?}: unexpected {err:?}"),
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

  /// Unresolved paths (`-A`, or `unsafe_new`) aren't verified.
  #[test]
  fn applies_only_to_resolved_paths() {
    let t = tree();
    let permissions = t.permissions();
    let path = t.d.join("x/a/f");
    let checked = check(&permissions, &path).unwrap();
    assert!(applies(&checked));
    assert!(applies_by_name(&checked));
    let unresolved = CheckedPath::unsafe_new(Cow::Borrowed(&path));
    assert!(!applies(&unresolved));
    assert!(!applies_by_name(&unresolved));
  }

  impl Tree {
    /// `d` joined with `parts`, one component at a time.
    fn at(&self, parts: &[&str]) -> PathBuf {
      parts
        .iter()
        .fold(self.d.clone(), |path, part| path.join(part))
    }

    /// Writes allowed in `d`, denied in `d/secret`.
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

    fn secret(&self) -> String {
      fs::read_to_string(self.at(&["secret", "f"])).unwrap()
    }

    /// What `d/secret` holds besides `f`.
    fn created_in_secret(&self) -> Vec<String> {
      fs::read_dir(self.at(&["secret"]))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != "f")
        .collect()
    }
  }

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
  fn write_file_options() -> OpenOptions {
    OpenOptions::write(true, false, false, None)
  }

  /// The open was refused, or it landed in `d/secret` and the check there
  /// denies it.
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
  #[test]
  fn a_write_after_a_swap_leaves_the_denied_file_as_it_was() {
    for kind in link_kinds() {
      for options in [
        OpenOptions::write(false, false, false, None),
        OpenOptions::write(false, true, false, None),
        write_file_options(),
      ] {
        let t = tree_linked(kind);
        let permissions = t.write_permissions();
        let path = t.at(&["x", "a", "f"]);
        let checked = check_write(&permissions, &path);
        t.swap_in_link();
        assert_refused(
          crate::std_fs::open_with_checked_path(options, &checked),
          &permissions,
        );
        assert_eq!(t.secret(), "SECRET", "{kind:?} {options:?}");
      }
    }
  }

  /// The race for a create: check `d/x/a/new`, swap `d/x` so that `a`
  /// links into `d/secret`, then create what was checked. Nothing appears
  /// in `d/secret`.
  #[test]
  fn nothing_is_created_under_a_swapped_folder() {
    for kind in link_kinds() {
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
        let t = tree_linked(kind);
        let permissions = t.write_permissions();
        let path = t.at(&["x", "a", "new"]);
        let checked = check_write(&permissions, &path);
        t.swap_in_link();
        assert_refused(
          crate::std_fs::open_with_checked_path(options, &checked),
          &permissions,
        );
        assert_eq!(
          t.created_in_secret(),
          Vec::<String>::new(),
          "{kind:?} {options:?}"
        );
      }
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
  #[test]
  fn writes_to_an_unchanged_path_behave_as_before() {
    use std::io::Write;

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
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      let mode = fs::metadata(&created).unwrap().permissions().mode();
      assert_eq!(mode & 0o777, 0o600);
    }
    #[cfg(not(unix))]
    assert!(created.is_file());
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

  /// A link put at a checked name since its check (moved there, say) isn't
  /// followed by a create or a write there: nothing changes, and nothing
  /// is created, where it leads. On Windows a junction, and file symlinks
  /// where this process may make them.
  #[test]
  fn a_create_doesnt_follow_a_link_put_at_its_name() {
    #[cfg(unix)]
    let plant = |target: &Path, link: &Path| {
      std::os::unix::fs::symlink(target, link).unwrap()
    };
    #[cfg(windows)]
    let plant = |target: &Path, link: &Path| {
      if target.is_dir() {
        junction::create(target, link).unwrap();
      } else {
        std::os::windows::fs::symlink_file(target, link).unwrap();
      }
    };
    let file_links = link_kinds().len() > 1 || cfg!(unix);
    let mut targets = vec![&["secret"][..]];
    if file_links {
      targets.extend([&["secret", "f"][..], &["secret", "planted"]]);
    }
    for target in targets {
      for options in [
        write_file_options(),
        OpenOptions::write(true, true, false, None),
        OpenOptions::write(true, false, true, None),
      ] {
        let t = tree();
        let permissions = t.write_permissions();
        let path = t.at(&["x", "a", "new"]);
        let checked = check_write(&permissions, &path);
        plant(&t.at(target), &path);
        let result = crate::std_fs::open_with_checked_path(options, &checked);
        assert!(result.is_err(), "{target:?} {options:?}: opened");
        assert_eq!(t.secret(), "SECRET", "{target:?} {options:?}");
        assert_eq!(
          t.created_in_secret(),
          Vec::<String>::new(),
          "{target:?} {options:?}"
        );
      }
    }
  }

  impl Tree {
    /// Adds what only `d/secret` holds: the file `only` (4321 bytes) and
    /// the symlink `link` to `target` (on Windows a junction to the folder
    /// `target`).
    fn with_markers(self) -> Self {
      fs::write(self.at(&["secret", "only"]), "x".repeat(4321)).unwrap();
      #[cfg(unix)]
      std::os::unix::fs::symlink("target", self.at(&["secret", "link"]))
        .unwrap();
      #[cfg(windows)]
      junction::create(
        self.at(&["secret", "target"]),
        self.at(&["secret", "link"]),
      )
      .unwrap();
      self
    }
  }

  /// The checks the metadata ops make (see `READ_RESOLVED` in `ops.rs`).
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
    for link in link_kinds() {
      for (op, parts, kind, act) in ops {
        let t = tree_linked(link).with_markers();
        let permissions = t.permissions();
        let path = t.at(parts);
        let checked = check_kind(&permissions, &path, kind);
        t.swap_in_link();
        let op = format!("{link:?} {op}");
        assert_metadata_refused(act(&checked), &permissions, kind, &op);
      }
    }
  }

  /// Held by every test that changes the working directory, which the
  /// tests running alongside share.
  static CWD: std::sync::Mutex<()> = std::sync::Mutex::new(());

  /// `RealFs::chdir` to `checked`, then back: its result, and the working
  /// directory before and after it.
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
  #[test]
  fn chdir_after_a_swap_stays_put() {
    for kind in link_kinds() {
      let t = tree_linked(kind);
      let permissions = t.permissions();
      let path = t.at(&["x", "a"]);
      let checked = check_kind(&permissions, &path, OpenAccessKind::Read);
      t.swap_in_link();
      let (result, cwd, now) = chdir_and_back(&checked);
      assert_eq!(now, cwd, "{kind:?}");
      assert_metadata_refused(
        result,
        &permissions,
        OpenAccessKind::Read,
        &format!("{kind:?} chdir"),
      );
    }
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

  thread_local! {
    /// Set for [`super::lstat`] on this thread to take its way for where
    /// `fstatat` refuses `AT_SYMLINK_NOFOLLOW_ANY` (before macOS 13).
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub(super) static NO_AT_SYMLINK_NOFOLLOW_ANY: std::cell::Cell<bool> =
      const { std::cell::Cell::new(false) };
  }

  /// Where `fstatat` refuses `AT_SYMLINK_NOFOLLOW_ANY` (before macOS 13),
  /// the metadata ops behave as they do elsewhere, and after a swap they
  /// still describe nothing in the denied folder.
  #[cfg(target_os = "macos")]
  #[test]
  fn metadata_without_at_symlink_nofollow_any_behaves_the_same() {
    NO_AT_SYMLINK_NOFOLLOW_ANY.set(true);
    metadata_of_an_unchanged_path_behaves_as_before();
    metadata_after_a_swap_never_describes_the_denied_folder();
    NO_AT_SYMLINK_NOFOLLOW_ANY.set(false);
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

  /// Windows: unchanged paths give what they gave before; a junction is
  /// followed by stat and realPath and described itself by lstat and
  /// readLink.
  #[cfg(windows)]
  #[test]
  fn windows_metadata_of_an_unchanged_path_behaves_as_before() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let permissions = t.permissions();
    let follow = OpenAccessKind::Read;
    let leaf = OpenAccessKind::ReadNoFollowLeaf;
    let f = t.at(&["x", "a", "f"]);
    let dir = t.at(&["x", "a"]);
    let b = t.at(&["x", "b"]);
    fs::create_dir(&b).unwrap();
    let j = t.at(&["x", "a", "j"]);
    junction::create(&b, &j).unwrap();

    for path in [&f, &dir] {
      let checked = check_kind(&permissions, path, follow);
      let stat = RealFs.stat_sync(&checked).unwrap();
      let file = crate::std_fs::open_for_stat_windows(path, false).unwrap();
      let expected = crate::std_fs::fs_stat_of(&file).unwrap();
      assert_eq!(fields(&stat), fields(&expected), "{}", path.display());
      assert_eq!(RealFs.realpath_sync(&checked).unwrap(), *path);
      let stat = RealFs.lstat_sync(&check_kind(&permissions, path, leaf));
      assert_eq!(stat.unwrap().is_file, path == &f);
    }
    let checked = check_kind(&permissions, &j, follow);
    assert!(RealFs.stat_sync(&checked).unwrap().is_directory);
    assert_eq!(RealFs.realpath_sync(&checked).unwrap(), b);
    let missing = t.at(&["x", "a", "missing"]);
    let checked = check_kind(&permissions, &missing, follow);
    let err = RealFs.stat_sync(&checked).map(|s| s.size).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);

    let checked = check_kind(&permissions, &j, leaf);
    assert!(RealFs.lstat_sync(&checked).unwrap().is_symlink);
    let target = RealFs.read_link_sync(&checked).unwrap();
    assert_eq!(deno_path_util::strip_unc_prefix(target), b);
    let checked = check_kind(&permissions, &f, leaf);
    assert!(RealFs.read_link_sync(&checked).is_err());

    let checked = check_kind(&permissions, &dir, follow);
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
      vec![(s("f"), true, false, false), (s("j"), false, false, true)]
    );

    let (result, _, now) = chdir_and_back(&checked);
    result.unwrap();
    assert_eq!(now, dir);
  }

  /// Windows: what the verified ops rely on. A folder held as they hold it
  /// can't be renamed or removed, nor can the folders above it be renamed,
  /// so acting by its path reaches it.
  #[cfg(windows)]
  #[test]
  fn windows_a_held_folder_and_those_above_it_stay_put() {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let move_file_ex = |from: &Path, to: &Path| {
      let wide = |path: &Path| {
        path
          .as_os_str()
          .encode_wide()
          .chain([0])
          .collect::<Vec<u16>>()
      };
      let (from, to) = (wide(from), wide(to));
      // SAFETY: both are NUL-terminated and live for the call.
      unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) != 0 }
    };
    let t = tree();
    let deep = t.at(&["x", "a", "deep"]);
    fs::create_dir(&deep).unwrap();
    let held = open_pinned_dir(&deep).unwrap();
    assert_eq!(landed(&held, &deep).unwrap(), Landed::Same);
    // The folder itself, its parent, its grandparent and the one above.
    let moves = [
      (deep.clone(), t.at(&["x", "a", "moved"])),
      (t.at(&["x", "a"]), t.at(&["x", "moved"])),
      (t.at(&["x"]), t.at(&["moved"])),
      (t.d.clone(), t.d.with_file_name("moved")),
    ];
    for (from, to) in &moves {
      let renamed = fs::rename(from, to);
      assert!(renamed.is_err(), "rename {}", from.display());
      assert!(!move_file_ex(from, to), "MoveFileExW {}", from.display());
    }
    // `deep` is empty: removing it is refused only by the hold.
    fs::remove_dir(&deep).unwrap_err();
    assert!(deep.is_dir());
    drop(held);
    fs::remove_dir(&deep).unwrap();
    rename_retrying(&t.at(&["x"]), &t.at(&["moved"]));
  }

  /// Windows: a deny rule naming a junction covers it reached through
  /// another junction to its folder, for lstat and readLink, which judge
  /// a link where it lives.
  #[cfg(windows)]
  #[test]
  fn windows_a_deny_rule_naming_a_junction_covers_it_through_an_alias() {
    let t = tree();
    let j = t.at(&["x", "a", "j"]);
    junction::create(t.at(&["hold_link"]), &j).unwrap();
    let alias = t.at(&["alias"]);
    junction::create(t.at(&["x"]), &alias).unwrap();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![t.d.to_string_lossy().into_owned()]),
        deny_read: Some(vec![j.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let leaf = OpenAccessKind::ReadNoFollowLeaf;
    let through_alias = t.at(&["alias", "a", "j"]);
    permissions
      .check_open(Cow::Borrowed(&through_alias), leaf, None)
      .unwrap_err();
    permissions
      .check_open(Cow::Borrowed(&j), leaf, None)
      .unwrap_err();
    let f = t.at(&["alias", "a", "f"]);
    let checked = check_kind(&permissions, &f, leaf);
    let checked = deno_path_util::strip_unc_prefix(checked.to_path_buf());
    assert_eq!(checked, t.at(&["x", "a", "f"]));
  }

  /// Windows: an import is read only from a file on a disk, not from a
  /// device or a pipe.
  #[cfg(windows)]
  #[test]
  fn windows_imports_are_files_on_a_disk() {
    let t = tree();
    let permissions = t.permissions();
    let f = t.at(&["x", "a", "f"]);
    let checked = check(&permissions, &f).unwrap();
    assert_eq!(read_to_string(open_read(&checked).unwrap()), "public");
    assert!(is_disk_file(&fs::File::open(&f).unwrap()));
    let nul = Path::new(r"\\.\NUL");
    assert!(!is_disk_file(&fs::File::open(nul).unwrap()));
    let err = open_read(&CheckedPath::unsafe_new(Cow::Borrowed(nul)))
      .map(drop)
      .unwrap_err();
    assert!(err.to_string().contains("not a file on a disk"), "{err}");
  }

  /// Windows: a path checked with a `\\?\` prefix (where the permission
  /// check's file system doesn't strip it) is where a handle reports it.
  #[cfg(windows)]
  #[test]
  fn landed_ignores_a_verbatim_prefix() {
    let same = |checked: &str, real: &str| {
      landed_at(Path::new(checked), Ok(PathBuf::from(real))).unwrap()
    };
    assert_eq!(same(r"\\?\C:\a\b", r"C:\a\b"), Landed::Same);
    assert_eq!(same(r"C:\a\b", r"\\?\C:\a\b"), Landed::Same);
    assert_eq!(
      same(r"\\?\UNC\server\share\b", r"\\server\share\b"),
      Landed::Same
    );
    assert_eq!(
      same(r"\\?\C:\a\b", r"C:\a\c"),
      Landed::Moved(PathBuf::from(r"C:\a\c"))
    );
  }

  /// A verbatim path is made a plain one as std's `read_link` makes it:
  /// a drive or UNC path whose plain form Win32 gives back unchanged; not
  /// a volume GUID path, nor a name Win32 would rewrite, nor a long one.
  #[test]
  fn user_path_strips_only_what_std_strips() {
    let wide = |path: &str| path.encode_utf16().collect::<Vec<u16>>();
    // As `GetFullPathNameW`: trailing dots and spaces dropped.
    let full_path = |path: &[u16]| {
      let path = String::from_utf16(path).unwrap();
      Some(wide(path.trim_end_matches(['.', ' '])))
    };
    let user = |path: &str| {
      String::from_utf16(&user_path(wide(path), full_path)).unwrap()
    };
    assert_eq!(user(r"\\?\C:\foo"), r"C:\foo");
    assert_eq!(user(r"\\?\UNC\server\share\x"), r"\\server\share\x");
    assert_eq!(user(r"\\?\C:\foo."), r"\\?\C:\foo.");
    assert_eq!(user(r"\\?\UNC\server\share\x "), r"\\?\UNC\server\share\x ");
    let volume = r"\\?\Volume{0b4c1e3e-0000-0000-0000-100000000000}\";
    assert_eq!(user(volume), volume);
    let long = format!(r"\\?\C:\{}", "a".repeat(300));
    assert_eq!(user(&long), long);
  }

  /// Windows: as `user_path_strips_only_what_std_strips`, with
  /// `GetFullPathNameW` itself (through a junction's stored target).
  #[cfg(windows)]
  #[test]
  fn windows_read_link_gives_what_std_gives() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let permissions = t.permissions();
    let j = t.at(&["x", "a", "j"]);
    junction::create(t.at(&["hold_link"]), &j).unwrap();
    let checked =
      check_kind(&permissions, &j, OpenAccessKind::ReadNoFollowLeaf);
    assert_eq!(
      RealFs.read_link_sync(&checked).unwrap(),
      fs::read_link(&j).unwrap()
    );
  }

  /// Windows: the short (8.3) name of `path`, in its folder as `path` has
  /// it; `None` where the volume makes no short names.
  #[cfg(windows)]
  fn short_name(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let wide = path
      .as_os_str()
      .encode_wide()
      .chain([0])
      .collect::<Vec<_>>();
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated and `buf` writable for its length.
    let len = unsafe {
      GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
    } as usize;
    if len == 0 || len >= buf.len() {
      return None;
    }
    let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    let leaf = short.file_name()?;
    (Some(leaf) != path.file_name()).then(|| path.with_file_name(leaf))
  }

  /// Windows: lstat and readLink of another name of a denied file or
  /// junction (its short name, a non-ASCII case variant), which the check
  /// matches as asked for, see the name it has (`Moved`) and are denied.
  #[cfg(windows)]
  #[test]
  fn windows_a_deny_rule_covers_another_name_of_what_it_names() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let file = t.at(&["x", "a", "secret_file.txt"]);
    fs::write(&file, "s").unwrap();
    let link = t.at(&["x", "a", "secret_junction"]);
    junction::create(t.at(&["hold_link"]), &link).unwrap();
    let upper = t.at(&["x", "a", "\u{c4}_secret.txt"]);
    fs::write(&upper, "s").unwrap();
    let denied = [&file, &link, &upper];
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![t.d.to_string_lossy().into_owned()]),
        deny_read: Some(
          denied
            .map(|path| path.to_string_lossy().into_owned())
            .to_vec(),
        ),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let leaf = OpenAccessKind::ReadNoFollowLeaf;
    let mut names = vec![t.at(&["x", "a", "\u{e4}_secret.txt"])];
    let short = [short_name(&file), short_name(&link)];
    if short.iter().any(Option::is_none) {
      #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
      {
        eprintln!("skipping the short-name cases: no 8.3 names on this volume");
      }
    }
    names.extend(short.into_iter().flatten());
    for asked in names {
      let op = asked.display().to_string();
      let checked = check_kind(&permissions, &asked, leaf);
      let stat = RealFs.lstat_sync(&checked);
      assert_metadata_refused(stat.map(|s| s.size), &permissions, leaf, &op);
      let target = RealFs.read_link_sync(&checked);
      assert_metadata_refused(target, &permissions, leaf, &op);
    }
  }

  /// Windows: chdir keeps the path as asked for (here through a junction),
  /// as before, once the folder it reaches is the one checked.
  #[cfg(windows)]
  #[test]
  fn windows_chdir_keeps_the_path_as_asked_for() {
    let t = tree();
    let permissions = t.permissions();
    let alias = t.at(&["alias"]);
    junction::create(t.at(&["x"]), &alias).unwrap();
    let asked = alias.join("a");
    let checked = check_kind(&permissions, &asked, OpenAccessKind::Read);
    let resolved = deno_path_util::strip_unc_prefix(checked.to_path_buf());
    assert_eq!(resolved, t.at(&["x", "a"]));
    let (result, _, now) = chdir_and_back(&checked);
    result.unwrap();
    assert_eq!(now, asked);
  }

  /// Truncating a folder fails, as before: `EISDIR` on Unix, access denied
  /// on Windows (as `CREATE_ALWAYS` gives), and nothing in it changes.
  #[test]
  fn truncating_a_folder_fails() {
    let t = tree();
    let permissions = t.write_permissions();
    let dir = t.at(&["x", "a"]);
    let checked = check_write(&permissions, &dir);
    let err =
      crate::std_fs::open_with_checked_path(write_file_options(), &checked)
        .map(drop)
        .unwrap_err();
    #[cfg(unix)]
    assert_eq!(err.kind(), io::ErrorKind::IsADirectory, "{err:?}");
    #[cfg(windows)]
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err:?}");
    assert_eq!(fs::read_to_string(dir.join("f")).unwrap(), "public");
  }

  impl Tree {
    /// Adds what `d/x/a` and `d/secret` both hold: the folder `dir` with
    /// the file `g` in it (and in `d/x/a/dir`, the link `inner` to
    /// `d/secret`; on Windows a junction), and `d/pub`, a file outside
    /// both.
    fn with_dirs(self) -> Self {
      for folder in [&["x", "a"][..], &["secret"]] {
        let dir = self.at(folder).join("dir");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("g"), folder.join("/")).unwrap();
      }
      let inner = self.at(&["x", "a", "dir", "inner"]);
      #[cfg(unix)]
      std::os::unix::fs::symlink(self.at(&["secret"]), inner).unwrap();
      #[cfg(windows)]
      junction::create(self.at(&["secret"]), inner).unwrap();
      fs::write(self.at(&["pub"]), "pub").unwrap();
      self
    }

    /// Writes allowed in `d`; reads and writes denied in `d/secret`.
    fn deny_both_permissions(&self) -> PermissionsContainer {
      let parser =
        RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
      let secret = self.at(&["secret"]).to_string_lossy().into_owned();
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_read: Some(vec![self.d.to_string_lossy().into_owned()]),
          allow_write: Some(vec![self.d.to_string_lossy().into_owned()]),
          deny_read: Some(vec![secret.clone()]),
          deny_write: Some(vec![secret]),
          ..Default::default()
        },
      )
      .unwrap();
      PermissionsContainer::new(Arc::new(parser), perms)
    }

    /// Everything `d/secret` holds, each entry with its mode, size,
    /// modification time, link count and contents (a link's target), to
    /// compare before and after an op.
    #[cfg(unix)]
    fn secret_state(&self) -> Vec<String> {
      use std::os::unix::fs::MetadataExt;

      let mut state = Vec::new();
      let mut pending = vec![self.at(&["secret"])];
      while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let contents = if meta.is_symlink() {
          fs::read_link(&path).unwrap().display().to_string()
        } else if meta.is_file() {
          fs::read_to_string(&path).unwrap()
        } else {
          for entry in fs::read_dir(&path).unwrap() {
            pending.push(entry.unwrap().path());
          }
          String::new()
        };
        state.push(format!(
          "{} {:o} {} {}.{} {} {contents:?}",
          path.strip_prefix(&self.d).unwrap().display(),
          meta.mode(),
          meta.len(),
          meta.mtime(),
          meta.mtime_nsec(),
          meta.nlink(),
        ));
      }
      state.sort();
      state
    }

    /// Windows: as the Unix `secret_state`, with each entry's attributes,
    /// size, modification time and contents (a link's target).
    #[cfg(windows)]
    fn secret_state(&self) -> Vec<String> {
      use std::os::windows::fs::MetadataExt;

      let mut state = Vec::new();
      let mut pending = vec![self.at(&["secret"])];
      while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let contents = if meta.is_symlink() {
          fs::read_link(&path).unwrap().display().to_string()
        } else if meta.is_file() {
          fs::read_to_string(&path).unwrap()
        } else {
          for entry in fs::read_dir(&path).unwrap() {
            pending.push(entry.unwrap().path());
          }
          String::new()
        };
        state.push(format!(
          "{} {:x} {} {} {contents:?}",
          path.strip_prefix(&self.d).unwrap().display(),
          meta.file_attributes(),
          meta.len(),
          meta.last_write_time(),
        ));
      }
      state.sort();
      state
    }
  }

  /// Whether a mutation was refused, or landed in `d/secret` where the
  /// check denies it (`kinds`: the checks of its first and second path);
  /// what went wrong otherwise.
  fn mutation_refused(
    result: FsResult<()>,
    permissions: &PermissionsContainer,
    kinds: &[OpenAccessKind],
  ) -> Result<(), String> {
    let recheck = |real: &Path, kind: OpenAccessKind| match permissions
      .check_open(Cow::Borrowed(real), kind, None)
    {
      Ok(_) => Err(format!("moved to {} and allowed", real.display())),
      Err(_) => Ok(()),
    };
    match result {
      Ok(()) => Err("succeeded".to_string()),
      Err(FsError::Moved(real)) => recheck(&real, kinds[0]),
      Err(FsError::DestinationMoved(real)) => recheck(&real, kinds[1]),
      // Refused on the way: a symlink there, or (Linux without openat2) a
      // symlink as the folder's last component, which isn't a folder.
      Err(FsError::Io(_)) => Ok(()),
      Err(err) => Err(format!("unexpected {err:?}")),
    }
  }

  /// The race for the ops that change a path, one step at a time: check
  /// the paths under `d/x/a`, swap `d/x` so that `a` links into
  /// `d/secret`, where reads and writes are denied, then act on what was
  /// checked. Nothing in `d/secret` is created, removed, renamed, linked
  /// or changed (bytes, mode, modification time, link count), and nothing
  /// of it is copied or moved out.
  #[cfg(unix)]
  #[test]
  fn mutations_after_a_swap_leave_the_denied_folder_as_it_was() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let write = OpenAccessKind::Write;
    let read = OpenAccessKind::Read;
    type Act = fn(&[CheckedPath]) -> FsResult<()>;
    type Paths<'a> = &'a [(&'a [&'a str], OpenAccessKind)];
    let ops: [(&str, Paths<'_>, Act); 18] = [
      ("mkdir", &[(&["x", "a", "new"], leaf)], |p| {
        RealFs.mkdir_sync(&p[0], false, Some(0o755))
      }),
      ("mkdir recursive", &[(&["x", "a", "n1", "n2"], leaf)], |p| {
        RealFs.mkdir_sync(&p[0], true, None)
      }),
      ("remove", &[(&["x", "a", "f"], leaf)], |p| {
        RealFs.remove_sync(&p[0], false)
      }),
      ("remove recursive", &[(&["x", "a", "dir"], leaf)], |p| {
        RealFs.remove_sync(&p[0], true)
      }),
      (
        "rename out",
        &[(&["x", "a", "f"], moved), (&["out"], leaf)],
        |p| RealFs.rename_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      (
        "rename in",
        &[(&["pub"], moved), (&["x", "a", "f"], leaf)],
        |p| RealFs.rename_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      (
        "link out",
        &[(&["x", "a", "f"], moved), (&["out"], leaf)],
        |p| RealFs.link_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      (
        "link in",
        &[(&["pub"], moved), (&["x", "a", "new"], leaf)],
        |p| RealFs.link_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      ("symlink", &[(&["x", "a", "new"], leaf)], |p| {
        let target = CheckedPath::unsafe_new(Cow::Borrowed(Path::new("t")));
        RealFs.symlink_sync(&target, &p[0], None)
      }),
      ("truncate", &[(&["x", "a", "f"], leaf)], |p| {
        RealFs.truncate_sync(&p[0], 0)
      }),
      ("chmod", &[(&["x", "a", "f"], write)], |p| {
        RealFs.chmod_sync(&p[0], 0o600)
      }),
      ("chown", &[(&["x", "a", "f"], write)], |p| {
        RealFs.chown_sync(&p[0], None, Some(nix::unistd::getgid().as_raw()))
      }),
      ("utime", &[(&["x", "a", "f"], write)], |p| {
        RealFs.utime_sync(&p[0], 1, 0, 1, 0)
      }),
      (
        "copyFile over",
        &[(&["pub"], read), (&["x", "a", "f"], write)],
        |p| RealFs.copy_file_sync(&p[0], &p[1]),
      ),
      (
        "copyFile new",
        &[(&["pub"], read), (&["x", "a", "new"], write)],
        |p| RealFs.copy_file_sync(&p[0], &p[1]),
      ),
      (
        "copyFile out",
        &[(&["x", "a", "f"], read), (&["out"], write)],
        |p| RealFs.copy_file_sync(&p[0], &p[1]),
      ),
      (
        "rename async",
        &[(&["x", "a", "f"], moved), (&["out"], leaf)],
        |p| {
          tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(RealFs.rename_async(
              p[0].as_owned(),
              p[1].as_owned(),
              SourceLink::Any,
            ))
        },
      ),
      ("remove async", &[(&["x", "a", "dir"], leaf)], |p| {
        tokio::runtime::Builder::new_current_thread()
          .enable_all()
          .build()
          .unwrap()
          .block_on(RealFs.remove_async(p[0].as_owned(), true))
      }),
    ];
    let mut failed = Vec::new();
    for (op, paths, act) in ops {
      let t = tree().with_dirs();
      let permissions = t.deny_both_permissions();
      let asked = paths
        .iter()
        .map(|(parts, _)| t.at(parts))
        .collect::<Vec<_>>();
      let kinds = paths.iter().map(|(_, kind)| *kind).collect::<Vec<_>>();
      let checked = asked
        .iter()
        .zip(&kinds)
        .map(|(path, kind)| check_kind(&permissions, path, *kind))
        .collect::<Vec<_>>();
      let before = t.secret_state();
      t.swap_in_link();
      if let Err(problem) =
        mutation_refused(act(&checked), &permissions, &kinds)
      {
        failed.push(format!("{op}: {problem}"));
      }
      if t.secret_state() != before {
        failed.push(format!("{op}: changed d/secret"));
      }
      if fs::symlink_metadata(t.at(&["out"])).is_ok() {
        failed.push(format!("{op}: created d/out"));
      }
    }
    assert_eq!(failed, Vec::<String>::new());
  }

  /// A recursive remove takes a link inside the tree away, never what it
  /// points to.
  #[cfg(unix)]
  #[test]
  fn a_recursive_remove_leaves_what_a_link_inside_points_to() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree().with_dirs();
    let permissions = t.deny_both_permissions();
    let before = t.secret_state();
    let dir = t.at(&["x", "a", "dir"]);
    let checked = permissions
      .check_open_strict(
        Cow::Borrowed(&dir),
        OpenAccessKind::WriteNoFollowLeaf,
        None,
      )
      .unwrap();
    assert!(checked.canonicalized());
    RealFs.remove_sync(&checked, true).unwrap();
    assert!(!dir.exists());
    assert_eq!(t.secret_state(), before);
  }

  /// Unchanged paths: the ops that change a path do what they did before.
  #[cfg(unix)]
  #[test]
  fn mutations_of_an_unchanged_path_behave_as_before() {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree().with_dirs();
    let permissions = t.deny_both_permissions();
    let check = |parts: &[&str], kind| {
      let checked = permissions
        .check_open(Cow::Owned(t.at(parts)), kind, None)
        .unwrap();
      assert!(checked.canonicalized());
      checked
    };
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let write = OpenAccessKind::Write;
    let os_error = |result: FsResult<()>| match result {
      Err(FsError::Io(err)) => err.raw_os_error(),
      other => panic!("unexpected {other:?}"),
    };
    let mode =
      |parts: &[&str]| fs::metadata(t.at(parts)).unwrap().mode() & 0o777;
    let a = |name: &str| t.at(&["x", "a", name]);
    std::os::unix::fs::symlink("f", a("to_f")).unwrap();
    std::os::unix::fs::symlink("dir", a("to_dir")).unwrap();

    // mkdir: with its mode; an existing name fails, but recursively a
    // folder (or a link to one) is fine; recursively, the missing folders
    // on the way are made too.
    RealFs
      .mkdir_sync(&check(&["x", "a", "m"], leaf), false, Some(0o700))
      .unwrap();
    assert_eq!(mode(&["x", "a", "m"]), 0o700);
    let err = RealFs.mkdir_sync(&check(&["x", "a", "m"], leaf), false, None);
    assert_eq!(os_error(err), Some(libc::EEXIST));
    for name in ["m", "to_dir"] {
      RealFs
        .mkdir_sync(&check(&["x", "a", name], leaf), true, None)
        .unwrap();
    }
    let err = RealFs.mkdir_sync(&check(&["x", "a", "f"], leaf), true, None);
    assert_eq!(os_error(err), Some(libc::EEXIST));
    let deep = check(&["x", "a", "m", "n", "o"], leaf);
    RealFs.mkdir_sync(&deep, true, Some(0o750)).unwrap();
    assert_eq!(mode(&["x", "a", "m", "n"]), 0o750);
    assert!(a("m").join("n").join("o").is_dir());
    let err =
      RealFs.mkdir_sync(&check(&["x", "a", "f", "n"], leaf), true, None);
    assert_eq!(os_error(err), Some(libc::ENOTDIR));

    // remove: a symlink itself, not what it points to; a folder only
    // empty, or recursively.
    RealFs
      .remove_sync(&check(&["x", "a", "to_f"], leaf), false)
      .unwrap();
    assert!(a("f").exists() && fs::symlink_metadata(a("to_f")).is_err());
    let err = RealFs.remove_sync(&check(&["x", "a", "dir"], leaf), false);
    assert_eq!(os_error(err), Some(libc::ENOTEMPTY));
    RealFs
      .remove_sync(&check(&["x", "a", "m"], leaf), true)
      .unwrap();
    assert!(!a("m").exists());
    let err = RealFs.remove_sync(&check(&["x", "a", "gone"], leaf), false);
    assert_eq!(os_error(err), Some(libc::ENOENT));

    // rename and link; a link links a symlink itself.
    RealFs
      .rename_sync(
        &check(&["pub"], moved),
        &check(&["x", "a", "p"], leaf),
        &SourceLink::Any,
      )
      .unwrap();
    assert_eq!(fs::read_to_string(a("p")).unwrap(), "pub");
    RealFs
      .link_sync(
        &check(&["x", "a", "p"], moved),
        &check(&["hard"], leaf),
        &SourceLink::Any,
      )
      .unwrap();
    assert_eq!(fs::metadata(a("p")).unwrap().nlink(), 2);
    RealFs
      .link_sync(
        &check(&["x", "a", "to_dir"], moved),
        &check(&["hl"], leaf),
        &SourceLink::Any,
      )
      .unwrap();
    assert!(fs::symlink_metadata(t.at(&["hl"])).unwrap().is_symlink());

    // symlink stores its target as given.
    let target = CheckedPath::unsafe_new(Cow::Borrowed(Path::new("../t")));
    RealFs
      .symlink_sync(&target, &check(&["x", "a", "s"], leaf), None)
      .unwrap();
    assert_eq!(fs::read_link(a("s")).unwrap(), Path::new("../t"));

    // truncate refuses a symlink as its last component.
    RealFs
      .truncate_sync(&check(&["x", "a", "f"], leaf), 2)
      .unwrap();
    assert_eq!(fs::read_to_string(a("f")).unwrap(), "pu");
    std::os::unix::fs::symlink("f", a("to_f")).unwrap();
    let err = RealFs.truncate_sync(&check(&["x", "a", "to_f"], leaf), 0);
    assert_eq!(os_error(err), Some(libc::ELOOP));

    // chmod, chown and utime follow a symlink (the check resolves it).
    let to_f = check(&["x", "a", "to_f"], write);
    RealFs.chmod_sync(&to_f, 0o640).unwrap();
    assert_eq!(mode(&["x", "a", "f"]), 0o640);
    let gid = nix::unistd::getgid().as_raw();
    RealFs.chown_sync(&to_f, None, Some(gid)).unwrap();
    RealFs.utime_sync(&to_f, 7, 0, 9, 500).unwrap();
    let meta = fs::metadata(a("f")).unwrap();
    assert_eq!((meta.atime(), meta.mtime(), meta.mtime_nsec()), (7, 9, 500));
    let dangling = t.at(&["x", "a", "dangling"]);
    std::os::unix::fs::symlink("gone", &dangling).unwrap();
    let err = RealFs.chmod_sync(&check(&["x", "a", "dangling"], write), 0o600);
    assert_eq!(os_error(err), Some(libc::ENOENT));

    // copyFile, small and large (cloned on macOS), over a file and anew,
    // keeping the source's mode; a folder is refused.
    for size in [5, 300 * 1024] {
      let data = (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>();
      fs::write(a("src"), &data).unwrap();
      fs::set_permissions(a("src"), fs::Permissions::from_mode(0o604)).unwrap();
      for name in ["f", &format!("new{size}")] {
        RealFs
          .copy_file_sync(
            &check(&["x", "a", "src"], OpenAccessKind::Read),
            &check(&["x", "a", name], write),
          )
          .unwrap();
        assert_eq!(fs::read(a(name)).unwrap(), data, "{name}");
        assert_eq!(mode(&["x", "a", name]), 0o604, "{name}");
      }
    }
    let err = RealFs.copy_file_sync(
      &check(&["x", "a", "dir"], OpenAccessKind::Read),
      &check(&["x", "a", "copy"], write),
    );
    assert_eq!(err.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(fs::symlink_metadata(a("copy")).is_err());
  }

  /// copyFile onto a dangling symlink fails as a write there does, small
  /// or large (cloned on macOS), and leaves the link as it was.
  #[cfg(unix)]
  #[test]
  fn a_copy_onto_a_dangling_symlink_is_not_found() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let permissions = t.write_permissions();
    let link = t.at(&["x", "a", "dangling"]);
    std::os::unix::fs::symlink("gone", &link).unwrap();
    for size in [5, 300 * 1024] {
      let src = t.at(&["x", "a", "src"]);
      fs::write(&src, vec![7u8; size]).unwrap();
      let from = check_kind(&permissions, &src, OpenAccessKind::Read);
      let to = check_kind(&permissions, &link, OpenAccessKind::Write);
      let err = RealFs.copy_file_sync(&from, &to).unwrap_err();
      assert_eq!(err.kind(), io::ErrorKind::NotFound, "{size}");
      assert_eq!(fs::read_link(&link).unwrap(), Path::new("gone"), "{size}");
    }
  }

  /// A rename or link acts only on what its check found at its source (see
  /// `SourceLink`): another link there, or a link where none was, is
  /// reported `Moved` to the source, for the op to look again; nothing is
  /// moved or linked.
  #[cfg(unix)]
  #[test]
  fn a_rename_or_link_moves_only_the_source_it_was_told_of() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _turn = TEST_TURN.lock().unwrap_or_else(|err| err.into_inner());
    let t = tree();
    let permissions = t.write_permissions();
    let l = t.at(&["x", "a", "l"]);
    std::os::unix::fs::symlink("f", &l).unwrap();
    let (f, m) = (t.at(&["x", "a", "f"]), t.at(&["x", "a", "m"]));
    let from =
      check_kind(&permissions, &l, OpenAccessKind::ReadWriteNoFollowLeaf);
    let file =
      check_kind(&permissions, &f, OpenAccessKind::ReadWriteNoFollowLeaf);
    let to = check_kind(&permissions, &m, OpenAccessKind::WriteNoFollowLeaf);
    let told = SourceLink::To(PathBuf::from("f"));
    let other = SourceLink::To(PathBuf::from("../elsewhere"));
    type Op = fn(&CheckedPath, &CheckedPath, &SourceLink) -> FsResult<()>;
    let ops: [Op; 2] = [
      |from, to, source| RealFs.rename_sync(from, to, source),
      |from, to, source| RealFs.link_sync(from, to, source),
    ];
    for op in ops {
      for (from, source) in [
        (&from, &SourceLink::NotALink),
        (&from, &other),
        (&file, &told),
      ] {
        match op(from, &to, source) {
          Err(FsError::Moved(real)) => assert_eq!(real, **from),
          result => panic!("{source:?}: {result:?}"),
        }
        assert!(fs::symlink_metadata(&*to).is_err());
      }
    }
    RealFs.rename_sync(&from, &to, &told).unwrap();
    assert_eq!(fs::read_link(&*to).unwrap(), Path::new("f"));
    RealFs
      .link_sync(
        &file,
        &check_kind(&permissions, &l, OpenAccessKind::WriteNoFollowLeaf),
        &SourceLink::NotALink,
      )
      .unwrap();
    assert_eq!(fs::read_to_string(&l).unwrap(), "public");
  }

  /// A clone (macOS) gets the mode the copy checked, read from the file it
  /// opened, not the one the source has when it is cloned (made
  /// executable in between, say).
  #[cfg(target_os = "macos")]
  #[test]
  fn a_clone_gets_the_mode_the_copy_checked() {
    use std::os::unix::fs::PermissionsExt;

    let t = tree();
    let permissions = t.write_permissions();
    let src = t.at(&["x", "a", "src"]);
    fs::write(&src, vec![1u8; 300 * 1024]).unwrap();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o644)).unwrap();
    let from = fs::File::open(&src).unwrap();
    let checked = from.metadata().unwrap().permissions().mode();
    fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
    let to = t.at(&["x", "a", "clone"]);
    let to = check_kind(&permissions, &to, OpenAccessKind::Write);
    assert!(clone_file(&from, &to, checked).unwrap());
    let mode = fs::metadata(&*to).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o644);
  }

  /// Moves on an extension's or a sandbox's thread (told what their source
  /// holds, see `SourceLink`) take turns: another one can't land at a
  /// move's source between its look there and its act. Here the second
  /// move is started in that window and waits until the first has acted,
  /// so the first moves the link it looked at.
  #[cfg(unix)]
  #[test]
  fn a_move_cant_land_between_another_moves_look_and_its_act() {
    use std::sync::mpsc;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _turn = TEST_TURN.lock().unwrap_or_else(|err| err.into_inner());
    let t = tree();
    let permissions = t.write_permissions();
    let a = |name: &str| t.at(&["x", "a", name]);
    std::os::unix::fs::symlink("f", a("in")).unwrap();
    std::os::unix::fs::symlink("../../secret/f", a("rel")).unwrap();
    let check =
      |path: PathBuf, kind| check_kind(&permissions, &path, kind).into_owned();
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let (from, to) = (check(a("in"), moved), check(a("linked"), leaf));
    let (rel, onto_in) = (check(a("rel"), moved), check(a("in"), leaf));
    let (done, waited) = mpsc::channel();
    let (early, finished_early) = mpsc::channel();
    let other = std::sync::Mutex::new(None);
    let other = std::sync::Arc::new(other);
    let started = other.clone();
    set_before_act(
      a("in"),
      Box::new(move || {
        let thread = std::thread::spawn(move || {
          let source = SourceLink::To(PathBuf::from("../../secret/f"));
          let result = RealFs.rename_sync(
            &rel.as_checked_path(),
            &onto_in.as_checked_path(),
            &source,
          );
          let _ = done.send(());
          result
        });
        let in_time =
          waited.recv_timeout(std::time::Duration::from_millis(300));
        early.send(in_time.is_ok()).unwrap();
        *started.lock().unwrap() = Some(thread);
      }),
    );
    RealFs
      .rename_sync(
        &from.as_checked_path(),
        &to.as_checked_path(),
        &SourceLink::To(PathBuf::from("f")),
      )
      .unwrap();
    assert!(
      !finished_early.recv().unwrap(),
      "the other move didn't wait"
    );
    let thread = other.lock().unwrap().take().unwrap();
    thread.join().unwrap().unwrap();
    assert_eq!(fs::read_link(a("linked")).unwrap(), Path::new("f"));
  }

  /// Windows: as `a_rename_or_link_moves_only_the_source_it_was_told_of`
  /// on Unix, with a junction as the link (a junction is a symlink here,
  /// to a folder): another link there, a link where none was, a folder
  /// where a link or file was, or a folder once a labelled move that can
  /// carry a link has been made, is reported `Moved` to the source;
  /// nothing is moved or linked.
  #[cfg(windows)]
  #[test]
  fn windows_a_rename_or_link_moves_only_the_source_it_was_told_of() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _turn = TEST_TURN.lock().unwrap_or_else(|err| err.into_inner());
    let t = tree();
    let permissions = t.write_permissions();
    let (sub, j) = (t.at(&["x", "a", "sub"]), t.at(&["x", "a", "j"]));
    fs::create_dir(&sub).unwrap();
    junction::create(&sub, &j).unwrap();
    let (f, m) = (t.at(&["x", "a", "f"]), t.at(&["x", "a", "m"]));
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let from = check_kind(&permissions, &j, moved);
    let file = check_kind(&permissions, &f, moved);
    let folder = check_kind(&permissions, &sub, moved);
    let to = check_kind(&permissions, &m, OpenAccessKind::WriteNoFollowLeaf);
    let told = SourceLink::To(fs::read_link(&j).unwrap());
    let other = SourceLink::To(t.at(&["secret"]));
    let walked = SourceLink::Folder(labelled_moves());
    let walked_before = SourceLink::Folder(labelled_moves().wrapping_sub(1));
    type Op = fn(&CheckedPath, &CheckedPath, &SourceLink) -> FsResult<()>;
    let ops: [Op; 2] = [
      |from, to, source| RealFs.rename_sync(from, to, source),
      |from, to, source| RealFs.link_sync(from, to, source),
    ];
    for op in ops {
      for (from, source) in [
        (&from, &SourceLink::NotALink),
        (&from, &SourceLink::File),
        (&from, &walked),
        (&from, &other),
        (&file, &told),
        (&folder, &SourceLink::File),
        (&folder, &walked_before),
      ] {
        match op(from, &to, source) {
          Err(FsError::Moved(real)) => assert_eq!(real, **from),
          result => panic!("{} {source:?}: {result:?}", from.display()),
        }
        assert!(fs::symlink_metadata(&*to).is_err());
      }
    }
    RealFs.rename_sync(&from, &to, &told).unwrap();
    assert_eq!(SourceLink::To(fs::read_link(&*to).unwrap()), told);
    let l = t.at(&["x", "a", "l"]);
    let l = check_kind(&permissions, &l, OpenAccessKind::WriteNoFollowLeaf);
    RealFs.link_sync(&file, &l, &SourceLink::File).unwrap();
    assert_eq!(fs::read_to_string(&*l).unwrap(), "public");
    let n = t.at(&["x", "a", "n"]);
    let n = check_kind(&permissions, &n, OpenAccessKind::WriteNoFollowLeaf);
    RealFs
      .rename_sync(&folder, &n, &SourceLink::Folder(labelled_moves()))
      .unwrap();
    assert!(n.is_dir());
  }

  /// Windows: as `a_move_cant_land_between_another_moves_look_and_its_act`
  /// on Unix, with junctions: a labelled move started between another's
  /// look at its source and its act waits until that one has acted.
  #[cfg(windows)]
  #[test]
  fn windows_a_move_cant_land_between_another_moves_look_and_its_act() {
    use std::sync::mpsc;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _turn = TEST_TURN.lock().unwrap_or_else(|err| err.into_inner());
    let t = tree();
    let permissions = t.write_permissions();
    let a = |name: &str| t.at(&["x", "a", name]);
    fs::create_dir(a("sub")).unwrap();
    junction::create(a("sub"), a("in")).unwrap();
    junction::create(t.at(&["secret"]), a("rel")).unwrap();
    let check =
      |path: PathBuf, kind| check_kind(&permissions, &path, kind).into_owned();
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let (from, to) = (check(a("in"), moved), check(a("linked"), leaf));
    let (rel, onto_in) = (check(a("rel"), moved), check(a("in"), leaf));
    let in_target = fs::read_link(a("in")).unwrap();
    let rel_target = fs::read_link(a("rel")).unwrap();
    let (done, waited) = mpsc::channel();
    let (early, finished_early) = mpsc::channel();
    let other = std::sync::Mutex::new(None);
    let other = std::sync::Arc::new(other);
    let started = other.clone();
    set_before_act(
      a("in"),
      Box::new(move || {
        let thread = std::thread::spawn(move || {
          let result = RealFs.rename_sync(
            &rel.as_checked_path(),
            &onto_in.as_checked_path(),
            &SourceLink::To(rel_target),
          );
          let _ = done.send(());
          result
        });
        let in_time =
          waited.recv_timeout(std::time::Duration::from_millis(300));
        early.send(in_time.is_ok()).unwrap();
        *started.lock().unwrap() = Some(thread);
      }),
    );
    RealFs
      .rename_sync(
        &from.as_checked_path(),
        &to.as_checked_path(),
        &SourceLink::To(in_target.clone()),
      )
      .unwrap();
    assert!(
      !finished_early.recv().unwrap(),
      "the other move didn't wait"
    );
    let thread = other.lock().unwrap().take().unwrap();
    thread.join().unwrap().unwrap();
    assert_eq!(fs::read_link(a("linked")).unwrap(), in_target);
  }

  /// Windows: runs `future` to its end on a runtime of its own.
  #[cfg(windows)]
  fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .build()
      .unwrap()
      .block_on(future)
  }

  /// Windows: the race for the ops that change a path, as
  /// `mutations_after_a_swap_leave_the_denied_folder_as_it_was` runs it on
  /// Unix: check the paths under `d/x/a`, swap `d/x` so that `a` is a
  /// junction (and, where this process may make one, a directory symlink)
  /// into `d/secret`, where reads and writes are denied, then act on what
  /// was checked. Nothing in `d/secret` is created, removed, renamed,
  /// linked or changed (names, bytes, attributes, modification time), and
  /// nothing of it is copied or moved out.
  #[cfg(windows)]
  #[test]
  fn windows_mutations_after_a_swap_leave_the_denied_folder_as_it_was() {
    use crate::FileSystem;
    use crate::FsFileType;
    use crate::std_fs::RealFs;

    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let write = OpenAccessKind::Write;
    let read = OpenAccessKind::Read;
    type Act = fn(&[CheckedPath]) -> FsResult<()>;
    type Paths<'a> = &'a [(&'a [&'a str], OpenAccessKind)];
    let ops: [(&str, Paths<'_>, Act); 19] = [
      ("mkdir", &[(&["x", "a", "new"], leaf)], |p| {
        RealFs.mkdir_sync(&p[0], false, None)
      }),
      ("mkdir recursive", &[(&["x", "a", "n1", "n2"], leaf)], |p| {
        RealFs.mkdir_sync(&p[0], true, None)
      }),
      ("remove", &[(&["x", "a", "f"], leaf)], |p| {
        RealFs.remove_sync(&p[0], false)
      }),
      ("remove recursive", &[(&["x", "a", "dir"], leaf)], |p| {
        RealFs.remove_sync(&p[0], true)
      }),
      (
        "rename out",
        &[(&["x", "a", "f"], moved), (&["out"], leaf)],
        |p| RealFs.rename_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      (
        "rename in",
        &[(&["pub"], moved), (&["x", "a", "f"], leaf)],
        |p| RealFs.rename_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      (
        "link out",
        &[(&["x", "a", "f"], moved), (&["out"], leaf)],
        |p| RealFs.link_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      (
        "link in",
        &[(&["pub"], moved), (&["x", "a", "new"], leaf)],
        |p| RealFs.link_sync(&p[0], &p[1], &SourceLink::Any),
      ),
      ("symlink", &[(&["x", "a", "new"], leaf)], |p| {
        let target = CheckedPath::unsafe_new(Cow::Borrowed(Path::new("t")));
        RealFs.symlink_sync(&target, &p[0], Some(FsFileType::File))
      }),
      ("junction", &[(&["x", "a", "new"], leaf)], |p| {
        let target = p[0].parent().unwrap().to_path_buf();
        let target = CheckedPath::unsafe_new(Cow::Owned(target));
        RealFs.symlink_sync(&target, &p[0], Some(FsFileType::Junction))
      }),
      ("truncate", &[(&["x", "a", "f"], leaf)], |p| {
        RealFs.truncate_sync(&p[0], 0)
      }),
      ("chmod", &[(&["x", "a", "f"], write)], |p| {
        RealFs.chmod_sync(&p[0], 0o444)
      }),
      ("utime", &[(&["x", "a", "f"], write)], |p| {
        RealFs.utime_sync(&p[0], 1, 0, 1, 0)
      }),
      (
        "copyFile over",
        &[(&["pub"], read), (&["x", "a", "f"], write)],
        |p| RealFs.copy_file_sync(&p[0], &p[1]),
      ),
      (
        "copyFile new",
        &[(&["pub"], read), (&["x", "a", "new"], write)],
        |p| RealFs.copy_file_sync(&p[0], &p[1]),
      ),
      (
        "copyFile out",
        &[(&["x", "a", "f"], read), (&["out"], write)],
        |p| RealFs.copy_file_sync(&p[0], &p[1]),
      ),
      (
        "rename async",
        &[(&["x", "a", "f"], moved), (&["out"], leaf)],
        |p| {
          block_on(RealFs.rename_async(
            p[0].as_owned(),
            p[1].as_owned(),
            SourceLink::Any,
          ))
        },
      ),
      ("remove async", &[(&["x", "a", "dir"], leaf)], |p| {
        block_on(RealFs.remove_async(p[0].as_owned(), true))
      }),
      ("mkdir async", &[(&["x", "a", "n1", "n2"], leaf)], |p| {
        block_on(RealFs.mkdir_async(p[0].as_owned(), true, None))
      }),
    ];
    let mut failed = Vec::new();
    for kind in link_kinds() {
      for (op, paths, act) in ops {
        let t = tree_linked(kind).with_dirs();
        let permissions = t.deny_both_permissions();
        let asked = paths
          .iter()
          .map(|(parts, _)| t.at(parts))
          .collect::<Vec<_>>();
        let kinds = paths.iter().map(|(_, kind)| *kind).collect::<Vec<_>>();
        let checked = asked
          .iter()
          .zip(&kinds)
          .map(|(path, kind)| check_kind(&permissions, path, *kind))
          .collect::<Vec<_>>();
        let before = t.secret_state();
        t.swap_in_link();
        if let Err(problem) =
          mutation_refused(act(&checked), &permissions, &kinds)
        {
          failed.push(format!("{kind:?} {op}: {problem}"));
        }
        if t.secret_state() != before {
          failed.push(format!("{kind:?} {op}: changed d/secret"));
        }
        if fs::symlink_metadata(t.at(&["out"])).is_ok() {
          failed.push(format!("{kind:?} {op}: created d/out"));
        }
      }
    }
    assert_eq!(failed, Vec::<String>::new());
  }

  /// Windows: a recursive remove takes a junction (or a directory symlink)
  /// inside the tree away, at any depth, never what it points to; it walks
  /// a deep tree, and removes read-only files in it (as std's
  /// `remove_dir_all` did).
  #[cfg(windows)]
  #[test]
  fn windows_a_recursive_remove_leaves_what_a_link_inside_points_to() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    for kind in link_kinds() {
      let t = tree().with_dirs();
      let dir = t.at(&["x", "a", "dir"]);
      let deep = dir.join("sub").join("deeper");
      fs::create_dir_all(&deep).unwrap();
      let secret_dir = t.at(&["secret", "dir"]);
      match kind {
        LinkKind::Link => junction::create(&secret_dir, deep.join("in")),
        LinkKind::DirSymlink => {
          std::os::windows::fs::symlink_dir(&secret_dir, deep.join("in"))
        }
      }
      .unwrap();
      let read_only = deep.join("read_only");
      fs::write(&read_only, "r").unwrap();
      let mut perms = fs::metadata(&read_only).unwrap().permissions();
      perms.set_readonly(true);
      fs::set_permissions(&read_only, perms).unwrap();
      let nested =
        (0..60).fold(dir.join("sub"), |path, i| path.join(format!("{i}")));
      fs::create_dir_all(&nested).unwrap();
      fs::write(nested.join("f"), "f").unwrap();
      let permissions = t.deny_both_permissions();
      let before = t.secret_state();
      let checked = permissions
        .check_open_strict(
          Cow::Borrowed(&dir),
          OpenAccessKind::WriteNoFollowLeaf,
          None,
        )
        .unwrap();
      assert!(checked.canonicalized());
      RealFs.remove_sync(&checked, true).unwrap();
      assert!(!dir.exists(), "{kind:?}");
      assert_eq!(t.secret_state(), before, "{kind:?}");
    }
  }

  /// Windows: unchanged paths, as
  /// `mutations_of_an_unchanged_path_behave_as_before` checks them on
  /// Unix: the ops that change a path do what they did before, but where
  /// Windows now does what Unix does (truncate refuses a link as its last
  /// component; a hard link of a symlink links the link).
  #[cfg(windows)]
  #[test]
  fn windows_mutations_of_an_unchanged_path_behave_as_before() {
    use std::os::windows::fs::MetadataExt;

    use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
    use windows_sys::Win32::Foundation::ERROR_CANT_RESOLVE_FILENAME;
    use windows_sys::Win32::Foundation::ERROR_DIR_NOT_EMPTY;
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::Foundation::ERROR_PATH_NOT_FOUND;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;

    use crate::FileSystem;
    use crate::FsFileType;
    use crate::std_fs::RealFs;

    let t = tree().with_dirs();
    let permissions = t.deny_both_permissions();
    let check = |parts: &[&str], kind| {
      let checked = permissions
        .check_open(Cow::Owned(t.at(parts)), kind, None)
        .unwrap();
      assert!(checked.canonicalized());
      checked
    };
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let write = OpenAccessKind::Write;
    let os_error = |result: FsResult<()>| match result {
      Err(FsError::Io(err)) => err.raw_os_error(),
      other => panic!("unexpected {other:?}"),
    };
    let code = |code: u32| Some(code as i32);
    let a = |name: &str| t.at(&["x", "a", name]);
    let read_only =
      |name: &str| fs::metadata(a(name)).unwrap().permissions().readonly();
    // Whether this process may make symlinks (an administrator, or
    // developer mode).
    let symlinks = link_kinds().len() > 1;
    junction::create(a("dir"), a("to_dir")).unwrap();

    // mkdir: an existing name fails, but recursively a folder (or a
    // junction to one) is fine; recursively, the missing folders on the
    // way are made too, and a file on the way fails as `create_dir_all`
    // fails; without, a missing folder is not found.
    let mkdir = |parts: &[&str], recursive| {
      RealFs.mkdir_sync(&check(parts, leaf), recursive, None)
    };
    mkdir(&["x", "a", "m"], false).unwrap();
    assert!(a("m").is_dir());
    let err = mkdir(&["x", "a", "m"], false);
    assert_eq!(os_error(err), code(ERROR_ALREADY_EXISTS));
    for name in ["m", "to_dir"] {
      mkdir(&["x", "a", name], true).unwrap();
    }
    let err = mkdir(&["x", "a", "f"], true);
    assert_eq!(os_error(err), code(ERROR_ALREADY_EXISTS));
    mkdir(&["x", "a", "m", "n", "o"], true).unwrap();
    assert!(a("m").join("n").join("o").is_dir());
    let err = mkdir(&["x", "a", "f", "n"], true);
    assert_eq!(os_error(err), code(ERROR_ALREADY_EXISTS));
    let err = mkdir(&["x", "a", "gone", "n"], false);
    assert_eq!(os_error(err), code(ERROR_PATH_NOT_FOUND));
    // A junction put since where the check found a missing folder is
    // `Moved` to where it leads, for the op to check that place.
    let checked = check(&["x", "a", "later", "p"], leaf);
    junction::create(a("dir"), a("later")).unwrap();
    match RealFs.mkdir_sync(&checked, true, None) {
      Err(FsError::Moved(real)) => assert_eq!(real, a("dir").join("p")),
      other => panic!("unexpected {other:?}"),
    }
    assert!(!a("dir").join("p").exists());
    junction::create(a("m"), a("to_m")).unwrap();

    // remove: a junction itself, not what it points to; a folder only
    // empty, or recursively; a read-only file is refused, as
    // `DeleteFileW` refuses it.
    let remove = |parts: &[&str], recursive| {
      RealFs.remove_sync(&check(parts, leaf), recursive)
    };
    remove(&["x", "a", "to_dir"], false).unwrap();
    assert!(a("dir").join("g").exists());
    assert!(fs::symlink_metadata(a("to_dir")).is_err());
    let err = remove(&["x", "a", "dir"], false);
    assert_eq!(os_error(err), code(ERROR_DIR_NOT_EMPTY));
    remove(&["x", "a", "to_m"], true).unwrap();
    assert!(a("m").join("n").is_dir());
    remove(&["x", "a", "m"], true).unwrap();
    assert!(!a("m").exists());
    let err = remove(&["x", "a", "gone"], false);
    assert_eq!(os_error(err), code(ERROR_FILE_NOT_FOUND));
    fs::write(a("ro"), "ro").unwrap();
    let mut perms = fs::metadata(a("ro")).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(a("ro"), perms).unwrap();
    let err = remove(&["x", "a", "ro"], false).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err:?}");
    assert!(a("ro").exists());

    // rename replaces what is at its new name, and a change of case
    // renames; link links, never replacing.
    let rename = |from: &[&str], to: &[&str]| {
      RealFs.rename_sync(
        &check(from, moved),
        &check(to, leaf),
        &SourceLink::Any,
      )
    };
    let link = |from: &[&str], to: &[&str]| {
      RealFs.link_sync(&check(from, moved), &check(to, leaf), &SourceLink::Any)
    };
    rename(&["pub"], &["x", "a", "p"]).unwrap();
    assert_eq!(fs::read_to_string(a("p")).unwrap(), "pub");
    fs::write(a("q"), "q").unwrap();
    rename(&["x", "a", "p"], &["x", "a", "q"]).unwrap();
    assert_eq!(fs::read_to_string(a("q")).unwrap(), "pub");
    assert!(!a("p").exists());
    rename(&["x", "a", "q"], &["x", "a", "Q"]).unwrap();
    let names = fs::read_dir(t.at(&["x", "a"]))
      .unwrap()
      .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
      .collect::<Vec<_>>();
    assert!(names.contains(&"Q".to_string()), "{names:?}");
    link(&["x", "a", "Q"], &["hard"]).unwrap();
    assert_eq!(fs::read_to_string(t.at(&["hard"])).unwrap(), "pub");
    let err = link(&["x", "a", "Q"], &["hard"]);
    assert_eq!(os_error(err), code(ERROR_ALREADY_EXISTS));
    if symlinks {
      std::os::windows::fs::symlink_file("Q", a("to_q")).unwrap();
      link(&["x", "a", "to_q"], &["hl"]).unwrap();
      assert!(fs::symlink_metadata(t.at(&["hl"])).unwrap().is_symlink());
    }

    // symlink stores its target as given; a junction its folder.
    let symlink = |target: &Path, parts: &[&str], file_type| {
      let target = CheckedPath::unsafe_new(Cow::Borrowed(target));
      RealFs.symlink_sync(&target, &check(parts, leaf), Some(file_type))
    };
    if symlinks {
      symlink(Path::new(r"..\t"), &["x", "a", "s"], FsFileType::File).unwrap();
      assert_eq!(fs::read_link(a("s")).unwrap(), Path::new(r"..\t"));
    }
    symlink(&a("dir"), &["x", "a", "j"], FsFileType::Junction).unwrap();
    let target = fs::read_link(a("j")).unwrap();
    assert_eq!(deno_path_util::strip_unc_prefix(target), a("dir"));

    // truncate refuses a link as its last component.
    RealFs
      .truncate_sync(&check(&["x", "a", "f"], leaf), 2)
      .unwrap();
    assert_eq!(fs::read_to_string(a("f")).unwrap(), "pu");
    let err = RealFs.truncate_sync(&check(&["x", "a", "j"], leaf), 0);
    assert_eq!(os_error(err), code(ERROR_CANT_RESOLVE_FILENAME));

    // chmod sets and clears the read-only attribute, and utime sets the
    // times, of a read-only file too, and of what a symlink leads to (the
    // check resolves it); a dangling one isn't found.
    RealFs
      .chmod_sync(&check(&["x", "a", "f"], write), 0o444)
      .unwrap();
    assert!(read_only("f"));
    RealFs
      .utime_sync(&check(&["x", "a", "f"], write), 7, 0, 9, 500)
      .unwrap();
    let modified = fs::metadata(a("f")).unwrap().modified().unwrap();
    let expected = std::time::UNIX_EPOCH + std::time::Duration::new(9, 500);
    assert_eq!(modified, expected);
    RealFs
      .chmod_sync(&check(&["x", "a", "f"], write), 0o666)
      .unwrap();
    assert!(!read_only("f"));
    if symlinks {
      std::os::windows::fs::symlink_file("f", a("to_f")).unwrap();
      RealFs
        .chmod_sync(&check(&["x", "a", "to_f"], write), 0o444)
        .unwrap();
      assert!(read_only("f"));
      RealFs
        .chmod_sync(&check(&["x", "a", "to_f"], write), 0o666)
        .unwrap();
      assert!(!read_only("f"));
      std::os::windows::fs::symlink_file("gone", a("dangling")).unwrap();
      let checked = check(&["x", "a", "dangling"], write);
      let err = RealFs.chmod_sync(&checked, 0o444);
      assert_eq!(os_error(err), code(ERROR_FILE_NOT_FOUND));
    }

    // copyFile, small and large, over a file and anew, keeping the
    // source's attributes and modification time, as CopyFileExW does; a
    // folder is refused.
    let source_time = 132_000_000_000_000_000u64;
    for size in [5, 300 * 1024] {
      let data = (0..size).map(|i| (i % 251) as u8).collect::<Vec<_>>();
      // A hidden file can't be written anew (`CREATE_ALWAYS`).
      let _ = fs::remove_file(a("src"));
      fs::write(a("src"), &data).unwrap();
      let src = fs::OpenOptions::new().write(true).open(a("src")).unwrap();
      let attributes = src.metadata().unwrap().file_attributes();
      set_basic_info(
        &src,
        attributes | FILE_ATTRIBUTE_HIDDEN,
        Some(source_time),
      )
      .unwrap();
      drop(src);
      for name in ["f", &format!("new{size}")] {
        RealFs
          .copy_file_sync(
            &check(&["x", "a", "src"], OpenAccessKind::Read),
            &check(&["x", "a", name], write),
          )
          .unwrap();
        assert_eq!(fs::read(a(name)).unwrap(), data, "{name}");
        let meta = fs::metadata(a(name)).unwrap();
        assert_ne!(meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN, 0, "{name}");
        assert_eq!(meta.last_write_time(), source_time, "{name}");
      }
    }
    let err = RealFs.copy_file_sync(
      &check(&["x", "a", "dir"], OpenAccessKind::Read),
      &check(&["x", "a", "copy"], write),
    );
    assert_eq!(err.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(fs::symlink_metadata(a("copy")).is_err());
  }

  /// Windows: the ops that change a path's last component itself, given
  /// another name of a denied file or folder (its short name, a non-ASCII
  /// case variant), which the check matches as asked for, see the name it
  /// has (`Moved`) and are denied; and a deny rule naming a file covers it
  /// through a junction to its folder (the leaf checks resolve the
  /// folder). Nothing denied changes.
  #[cfg(windows)]
  #[test]
  fn windows_a_deny_rule_covers_another_name_of_what_a_mutation_names() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let file = t.at(&["x", "a", "secret_file.txt"]);
    fs::write(&file, "s").unwrap();
    let upper = t.at(&["x", "a", "\u{c4}_secret.txt"]);
    fs::write(&upper, "s").unwrap();
    let folder = t.at(&["x", "a", "secret_folder"]);
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("g"), "g").unwrap();
    let denied = [&file, &upper, &folder];
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let rules = denied
      .map(|path| path.to_string_lossy().into_owned())
      .to_vec();
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![t.d.to_string_lossy().into_owned()]),
        allow_write: Some(vec![t.d.to_string_lossy().into_owned()]),
        deny_read: Some(rules.clone()),
        deny_write: Some(rules),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let pub_file = t.at(&["pub"]);
    let out = t.at(&["out"]);
    let mut names = vec![t.at(&["x", "a", "\u{e4}_secret.txt"])];
    let short = [short_name(&file), short_name(&folder)];
    if short.iter().any(Option::is_none) {
      #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
      {
        eprintln!("skipping the short-name cases: no 8.3 names on this volume");
      }
    }
    names.extend(short.into_iter().flatten());
    type Act = fn(&[CheckedPath]) -> FsResult<()>;
    let ops: [(&str, bool, [OpenAccessKind; 2], Act); 6] = [
      ("remove", false, [leaf, leaf], |p| {
        RealFs.remove_sync(&p[0], false)
      }),
      ("remove recursive", false, [leaf, leaf], |p| {
        RealFs.remove_sync(&p[0], true)
      }),
      ("rename out", false, [moved, leaf], |p| {
        RealFs.rename_sync(&p[0], &p[1], &SourceLink::Any)
      }),
      ("rename onto", true, [moved, leaf], |p| {
        RealFs.rename_sync(&p[0], &p[1], &SourceLink::Any)
      }),
      ("link out", false, [moved, leaf], |p| {
        RealFs.link_sync(&p[0], &p[1], &SourceLink::Any)
      }),
      ("truncate", false, [leaf, leaf], |p| {
        RealFs.truncate_sync(&p[0], 0)
      }),
    ];
    let mut failed = Vec::new();
    for asked in &names {
      for (op, onto, kinds, act) in ops {
        fs::write(&pub_file, "pub").unwrap();
        // `rename onto` moves `d/pub` onto the other name; the others act
        // on that name (into `d/out`).
        let paths = if onto {
          [&pub_file, asked]
        } else {
          [asked, &out]
        };
        let checked = paths
          .iter()
          .zip(kinds)
          .map(|(path, kind)| {
            let checked = permissions
              .check_open_strict(Cow::Borrowed(path.as_path()), kind, None)
              .unwrap();
            assert!(checked.canonicalized());
            checked
          })
          .collect::<Vec<_>>();
        let what = format!("{op} {}", asked.display());
        let result = act(&checked);
        // Refused for the name the file has, not for another reason.
        let moved = matches!(
          result,
          Err(FsError::Moved(_) | FsError::DestinationMoved(_))
        );
        if let Err(problem) = mutation_refused(result, &permissions, &kinds) {
          failed.push(format!("{what}: {problem}"));
        } else if !moved {
          failed.push(format!("{what}: refused, but not as moved"));
        }
        if fs::symlink_metadata(&out).is_ok() {
          failed.push(format!("{what}: created d/out"));
          let _ = fs::remove_file(&out);
        }
      }
    }
    assert_eq!(failed, Vec::<String>::new());
    for path in [&file, &upper] {
      assert_eq!(fs::read_to_string(path).unwrap(), "s");
    }
    assert_eq!(fs::read_to_string(folder.join("g")).unwrap(), "g");

    let alias = t.at(&["alias"]);
    junction::create(t.at(&["x"]), &alias).unwrap();
    let through_alias = t.at(&["alias", "a", "secret_file.txt"]);
    permissions
      .check_open(Cow::Borrowed(&through_alias), leaf, None)
      .unwrap_err();
  }

  /// Windows: a verified copyFile keeps the source's named streams (the
  /// Mark of the Web, `Zone.Identifier`, and any other), copied by handle,
  /// anew and over an existing file.
  #[cfg(windows)]
  #[test]
  fn windows_a_copy_keeps_named_streams() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let permissions = t.write_permissions();
    let src = t.at(&["x", "a", "setup.exe"]);
    fs::write(&src, "MZ").unwrap();
    let zone = "[ZoneTransfer]\r\nZoneId=3\r\n";
    let stream = |path: &Path, name: &str| {
      let mut path = path.as_os_str().to_owned();
      path.push(format!(":{name}"));
      PathBuf::from(path)
    };
    fs::write(stream(&src, "Zone.Identifier"), zone).unwrap();
    fs::write(stream(&src, "second"), vec![7u8; 70 * 1024]).unwrap();
    let existing = t.at(&["x", "a", "existing.exe"]);
    fs::write(&existing, "old").unwrap();
    for to in [t.at(&["x", "a", "copy.exe"]), existing] {
      RealFs
        .copy_file_sync(
          &check_kind(&permissions, &src, OpenAccessKind::Read),
          &check_kind(&permissions, &to, OpenAccessKind::Write),
        )
        .unwrap();
      assert_eq!(fs::read_to_string(&to).unwrap(), "MZ");
      let copied = fs::read_to_string(stream(&to, "Zone.Identifier"));
      assert_eq!(copied.unwrap(), zone, "{}", to.display());
      let copied = fs::read(stream(&to, "second")).unwrap();
      assert_eq!(copied, vec![7u8; 70 * 1024], "{}", to.display());
    }
  }

  /// Windows: a verified copyFile refuses a source encrypted with EFS (a
  /// copy by handle would write it decrypted) and creates nothing; where
  /// this runner can't encrypt a file, only the attribute check runs.
  #[cfg(windows)]
  #[test]
  fn windows_a_copy_refuses_an_encrypted_source() {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::EncryptFileW;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_ENCRYPTED;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let err = refuse_encrypted(FILE_ATTRIBUTE_ENCRYPTED | 0x20).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    refuse_encrypted(0x20).unwrap();

    let t = tree();
    let permissions = t.write_permissions();
    let src = t.at(&["x", "a", "efs"]);
    fs::write(&src, "plain").unwrap();
    let wide = src.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    // SAFETY: `wide` is NUL-terminated and lives for the call.
    if unsafe { EncryptFileW(wide.as_ptr()) } == 0 {
      #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
      {
        eprintln!("skipping the EFS copy: {}", io::Error::last_os_error());
      }
      return;
    }
    let to = t.at(&["x", "a", "efs_copy"]);
    let err = RealFs
      .copy_file_sync(
        &check_kind(&permissions, &src, OpenAccessKind::Read),
        &check_kind(&permissions, &to, OpenAccessKind::Write),
      )
      .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Unsupported, "{err:?}");
    assert!(fs::symlink_metadata(&to).is_err());
  }

  /// Windows: a copy's destination that turns out to be its source (here
  /// a second handle to it) is refused before it is truncated.
  #[cfg(windows)]
  #[test]
  fn windows_a_copy_onto_its_own_source_is_refused() {
    let t = tree();
    let f = t.at(&["x", "a", "f"]);
    let from = fs::File::open(&f).unwrap();
    let to = fs::OpenOptions::new().write(true).open(&f).unwrap();
    let err = check_copy_target(&from, &to).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    let other = fs::File::open(t.at(&["secret", "f"])).unwrap();
    check_copy_target(&from, &other).unwrap();
    assert_eq!(fs::read_to_string(&f).unwrap(), "public");
  }

  /// Windows: mkdir, rename and link don't make an entry whose name Win32
  /// takes for a device (`NUL`, `COM1`), which Win32 tools couldn't
  /// remove: `ERROR_INVALID_NAME`, and nothing is made. Where this system
  /// doesn't take a name for a device, it isn't checked.
  #[cfg(windows)]
  #[test]
  fn windows_no_entry_is_made_with_a_device_name() {
    use windows_sys::Win32::Foundation::ERROR_INVALID_NAME;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree().with_dirs();
    let permissions = t.deny_both_permissions();
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let moved = OpenAccessKind::ReadWriteNoFollowLeaf;
    let a = t.at(&["x", "a"]);
    let invalid = |result: FsResult<()>, what: &str| match result {
      Err(FsError::Io(err)) => {
        assert_eq!(
          err.raw_os_error(),
          Some(ERROR_INVALID_NAME as i32),
          "{what}"
        )
      }
      other => panic!("{what}: unexpected {other:?}"),
    };
    for name in ["NUL", "COM1"] {
      let path = a.join(name);
      if !is_device_name(&path) {
        #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
        {
          eprintln!("skipping {name}: not a device name here");
        }
        continue;
      }
      let checked = check_kind(&permissions, &path, leaf);
      for recursive in [false, true] {
        invalid(RealFs.mkdir_sync(&checked, recursive, None), name);
      }
      let pub_file = t.at(&["pub"]);
      let from = check_kind(&permissions, &pub_file, moved);
      invalid(RealFs.rename_sync(&from, &checked, &SourceLink::Any), name);
      invalid(RealFs.link_sync(&from, &checked, &SourceLink::Any), name);
      let made = fs::read_dir(&a)
        .unwrap()
        .map(|entry| {
          entry.unwrap().file_name().to_string_lossy().to_lowercase()
        })
        .filter(|entry| *entry == name.to_lowercase())
        .collect::<Vec<_>>();
      assert_eq!(made, Vec::<String>::new());
      assert_eq!(fs::read_to_string(t.at(&["pub"])).unwrap(), "pub");
    }
  }

  /// Windows: an op's error names an absolute path as the program wrote it
  /// (here with `/`), as the op's `context_path` shows the checked path,
  /// while the op acts on, and deny rules match, its normalised form.
  #[cfg(windows)]
  #[test]
  fn windows_an_op_error_names_the_path_as_written() {
    use windows_sys::Win32::Foundation::ERROR_DIR_NOT_EMPTY;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let t = tree();
    let permissions = t.write_permissions();
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let written = format!("{}/x/a", t.d.display());
    let checked = permissions
      .check_open(Cow::Borrowed(Path::new(&written)), leaf, None)
      .unwrap();
    assert!(checked.canonicalized());
    let shown =
      <CheckedPath as AsRef<ende_permissions::PathWithRequested>>::as_ref(
        &checked,
      )
      .display()
      .to_string();
    assert_eq!(shown, written);
    let err = RealFs
      .remove_sync(&checked, false)
      .map_err(|err| match err {
        FsError::Io(err) => err.raw_os_error(),
        other => panic!("unexpected {other:?}"),
      });
    assert_eq!(err, Err(Some(ERROR_DIR_NOT_EMPTY as i32)));
    let denied = format!("{}/secret/f", t.d.display());
    permissions
      .check_open(Cow::Borrowed(Path::new(&denied)), leaf, None)
      .unwrap_err();
  }
}
