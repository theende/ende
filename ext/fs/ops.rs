// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::cell::RefCell;
use std::error::Error;
use std::fmt::Formatter;
use std::io;
use std::io::SeekFrom;
use std::path::Path;
use std::path::PathBuf;
use std::path::StripPrefixError;
use std::rc::Rc;

use boxed_error::Boxed;
use deno_error::JsErrorBox;
use ende_core::CancelFuture;
use ende_core::CancelHandle;
use ende_core::FastString;
use ende_core::FromV8;
use ende_core::OpState;
use ende_core::Resource;
use ende_core::ResourceId;
use ende_core::ToV8;
use ende_core::convert::Uint8Array;
use ende_core::error::ResourceError;
use ende_core::op2;
use ende_io::fs::FileResource;
use ende_io::fs::FsError;
use ende_io::fs::FsResult;
use ende_io::fs::FsStat;
use ende_permissions::CheckedPath;
use ende_permissions::CheckedPathBuf;
use ende_permissions::OpenAccessKind;
use ende_permissions::PathWithRequested;
use ende_permissions::PermissionCheckError;
use rand::Rng;
use rand::rngs::ThreadRng;
use rand::thread_rng;

use crate::OpenOptions;
use crate::interface::FileSystemRc;
use crate::interface::FsDirEntry;
use crate::interface::FsFileType;
use crate::interface::FsReadDirRc;
use crate::interface::SourceLink;
use crate::verified::recheck_moved;
use crate::verified::recheck_moved_strict;
use crate::verified::retry_moved;

#[derive(Debug, Boxed, deno_error::JsError)]
pub struct FsOpsError(pub Box<FsOpsErrorKind>);

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum FsOpsErrorKind {
  #[class(inherit)]
  #[error("{0}")]
  Io(#[source] std::io::Error),
  #[class(inherit)]
  #[error("{0}")]
  OperationError(#[source] OperationError),
  #[class(inherit)]
  #[error(transparent)]
  Permission(#[from] PermissionCheckError),
  #[class(inherit)]
  #[error(transparent)]
  Resource(#[from] ResourceError),
  #[class("InvalidData")]
  #[error("File name or path {0:?} is not valid UTF-8")]
  InvalidUtf8(std::ffi::OsString),
  #[class(generic)]
  #[error("{0}")]
  StripPrefix(#[from] StripPrefixError),
  #[class(inherit)]
  #[error("{0}")]
  Canceled(#[from] ende_core::Canceled),
  #[class(type)]
  #[error("Invalid seek mode: {0}")]
  InvalidSeekMode(i32),
  #[class(generic)]
  #[error("Invalid control character in prefix or suffix: {0:?}")]
  InvalidControlCharacter(String),
  #[class(generic)]
  #[error("Invalid character in prefix or suffix: {0:?}")]
  InvalidCharacter(String),
  #[cfg(windows)]
  #[class(generic)]
  #[error("Invalid trailing character in suffix")]
  InvalidTrailingCharacter,
  #[class(inherit)]
  #[error(transparent)]
  Other(JsErrorBox),
}

impl From<FsError> for FsOpsError {
  fn from(err: FsError) -> Self {
    match err {
      FsError::Io(err) => FsOpsErrorKind::Io(err),
      FsError::FileBusy => FsOpsErrorKind::Resource(ResourceError::Unavailable),
      FsError::NotSupported => {
        FsOpsErrorKind::Other(JsErrorBox::not_supported())
      }
      FsError::PermissionCheck(err) => FsOpsErrorKind::Permission(err),
      FsError::JoinError(err) => {
        FsOpsErrorKind::Other(JsErrorBox::from_err(err))
      }
      err @ (FsError::Moved(_) | FsError::DestinationMoved(_)) => {
        FsOpsErrorKind::Other(JsErrorBox::from_err(err))
      }
    }
    .into_box()
  }
}

#[derive(Debug)]
struct ReadDirResource(FsReadDirRc);

impl Resource for ReadDirResource {
  fn name(&self) -> Cow<'_, str> {
    "readDir".into()
  }
}

#[op2]
#[string]
pub fn op_fs_cwd(state: &mut OpState) -> Result<String, FsOpsError> {
  let fs = state.borrow::<FileSystemRc>();
  let path = fs.cwd()?;
  let path_str = path_into_string(path.into_os_string())?;
  Ok(path_str)
}

/// (Ende only.) The check for an op that reads a path's metadata or lists
/// it by its name, following symlinks (stat, readDir, chdir, realPath): it
/// resolves the path, so the op can act on the path the check matched
/// rules against (see `verified`), and checks again where it led if that
/// changed in between.
const READ_RESOLVED: OpenAccessKind = OpenAccessKind::Read;

/// (Ende only.) As [`READ_RESOLVED`], for an op on a path's last component
/// itself (lstat, readLink): the folder holding it is resolved.
const READ_LEAF_RESOLVED: OpenAccessKind = OpenAccessKind::ReadNoFollowLeaf;

/// (Ende only.) As [`READ_LEAF_RESOLVED`], for an op that changes a path's
/// last component itself (mkdir, remove, truncate, and the new name of a
/// rename, link or symlink).
const WRITE_LEAF_RESOLVED: OpenAccessKind = OpenAccessKind::WriteNoFollowLeaf;

/// (Ende only.) As [`READ_LEAF_RESOLVED`], for what a rename moves and a
/// link links.
const READ_WRITE_LEAF_RESOLVED: OpenAccessKind =
  OpenAccessKind::ReadWriteNoFollowLeaf;

/// (Ende only.) As [`READ_RESOLVED`], for an op that changes what a path
/// leads to, following symlinks (chmod, chown, utime, and where copyFile
/// copies to).
const WRITE_RESOLVED: OpenAccessKind = OpenAccessKind::Write;

#[op2(fast, stack_trace)]
pub fn op_fs_chdir(
  state: &mut OpState,
  #[string] directory: &str,
) -> Result<(), FsOpsError> {
  // The working directory is the whole process's: changing it from an
  // extension or a sandbox would change what the app's relative paths
  // mean. (Ende only.)
  ende_permissions::check_not_labelled(
    "Ende.chdir()",
    "changes the working directory of the whole process",
  )?;
  let d = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(directory)),
      READ_RESOLVED,
      Some("Ende.chdir()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &d,
    READ_RESOLVED,
    "Ende.chdir()",
    |d| fs.chdir(d),
  )?
  .context_path("chdir", &d)
}

#[op2]
pub fn op_fs_umask(
  state: &mut OpState,
  mask: Option<u32>,
) -> Result<u32, FsOpsError>
where
{
  state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_sys("umask", "Ende.umask()")?;
  state.borrow::<FileSystemRc>().umask(mask).context("umask")
}

#[derive(FromV8, Default, Debug, Clone, Copy)]
pub(crate) struct FsOpenOptions {
  #[from_v8(default)]
  read: bool,
  #[from_v8(default)]
  write: bool,
  #[from_v8(default)]
  create: bool,
  #[from_v8(default)]
  truncate: bool,
  #[from_v8(default)]
  append: bool,
  #[from_v8(default)]
  create_new: bool,
  #[from_v8(default)]
  mode: Option<u32>,
}

impl From<FsOpenOptions> for OpenOptions {
  fn from(options: FsOpenOptions) -> Self {
    OpenOptions {
      read: options.read,
      write: options.write,
      create: options.create,
      truncate: options.truncate,
      append: options.append,
      create_new: options.create_new,
      custom_flags: None,
      mode: options.mode,
    }
  }
}

#[op2(stack_trace)]
#[smi]
pub fn op_fs_open_sync(
  state: &mut OpState,
  #[string] path: &str,
  #[scoped] options: Option<FsOpenOptions>,
) -> Result<ResourceId, FsOpsError> {
  let options = match options {
    Some(options) => OpenOptions::from(options),
    None => OpenOptions::read(),
  };
  let path = Path::new(path);

  let fs = state.borrow::<FileSystemRc>().clone();
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(path),
      options.access_kind(),
      Some("Ende.openSync()"),
    )?;
  check_labelled_mode(&path, &options)?;
  // (Ende only.) If the path changed between check and open, check where
  // it led and try once more there.
  let file = retry_moved_open(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    &options,
    options.access_kind(),
    "Ende.openSync()",
    |path| fs.open_sync(path, options),
  )?
  .context_path("open", &path)?;
  let rid = state
    .resource_table
    .add(FileResource::new(file, "fsFile".to_string()));
  Ok(rid)
}

#[op2(stack_trace)]
#[smi]
pub async fn op_fs_open_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  #[scoped] options: Option<FsOpenOptions>,
) -> Result<ResourceId, FsOpsError> {
  let options = match options {
    Some(options) => OpenOptions::from(options),
    None => OpenOptions::read(),
  };
  let path = PathBuf::from(path);

  let (fs, path) = {
    let mut state = state.borrow_mut();
    (
      state.borrow::<FileSystemRc>().clone(),
      state
        .borrow_mut::<ende_permissions::PermissionsContainer>()
        .check_open(
          Cow::Owned(path),
          options.access_kind(),
          Some("Ende.open()"),
        )?,
    )
  };
  check_labelled_mode(&path, &options)?;
  let file = match fs.clone().open_async(path.as_owned(), options).await {
    // (Ende only.) See op_fs_open_sync.
    Err(FsError::Moved(real)) => {
      let real = recheck_moved(
        state
          .borrow()
          .borrow::<ende_permissions::PermissionsContainer>(),
        real,
        &path,
        options.access_kind(),
        "Ende.open()",
      )?;
      check_labelled_mode(&real, &options)?;
      fs.open_async(real, options).await
    }
    result => result,
  }
  .context_path("open", &path)?;

  let rid = state
    .borrow_mut()
    .resource_table
    .add(FileResource::new(file, "fsFile".to_string()));
  Ok(rid)
}

#[op2(stack_trace)]
pub fn op_fs_mkdir_sync(
  state: &mut OpState,
  #[string] path: &str,
  recursive: bool,
  mode: Option<u32>,
) -> Result<(), FsOpsError> {
  let mode = mode.unwrap_or(0o777) & 0o777;

  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      WRITE_LEAF_RESOLVED,
      Some("Ende.mkdirSync()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    WRITE_LEAF_RESOLVED,
    "Ende.mkdirSync()",
    |path| fs.mkdir_sync(path, recursive, Some(mode)),
  )?
  .context_path("mkdir", &path)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_mkdir_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  recursive: bool,
  mode: Option<u32>,
) -> Result<(), FsOpsError> {
  let mode = mode.unwrap_or(0o777) & 0o777;

  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        WRITE_LEAF_RESOLVED,
        Some("Ende.mkdir()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  // (Ende only.) See op_fs_open_sync.
  retry_moved_async(
    &state,
    &path,
    WRITE_LEAF_RESOLVED,
    "Ende.mkdir()",
    |path| fs.mkdir_async(path, recursive, Some(mode)),
  )
  .await?
  .context_path("mkdir", &path)?;

  Ok(())
}

#[cfg(unix)]
#[op2(fast, stack_trace)]
pub fn op_fs_chmod_sync(
  state: &mut OpState,
  #[string] path: &str,
  mode: u32,
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      WRITE_RESOLVED,
      Some("Ende.chmodSync()"),
    )?;
  check_labelled_chmod(&path, mode)?;
  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved_then(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    Recheck::of(WRITE_RESOLVED),
    "Ende.chmodSync()",
    |real| check_labelled_chmod(real, mode),
    |path| fs.chmod_sync(path, mode),
  )?
  .context_path("chmod", &path)?;
  Ok(())
}

/// On an extension's or a sandbox's thread, a mode that makes a file
/// executable is only set in its own folder (see
/// `ende_permissions::check_labelled_mode`). (Ende only.)
#[cfg(unix)]
fn check_labelled_chmod(path: &Path, mode: u32) -> Result<(), FsOpsError> {
  ende_permissions::check_labelled_mode(
    ende_permissions::current_thread_label().as_ref(),
    Some(path),
    mode,
  )?;
  Ok(())
}

#[cfg(not(unix))]
#[op2(fast, stack_trace)]
pub fn op_fs_chmod_sync(
  state: &mut OpState,
  #[string] path: &str,
  mode: i32,
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      WRITE_RESOLVED,
      Some("Ende.chmodSync()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync. No labelled mode check: Windows has
  // no executable bit (see `check_labelled_chmod`).
  retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    WRITE_RESOLVED,
    "Ende.chmodSync()",
    |path| fs.chmod_sync(path, mode),
  )?
  .context_path("chmod", &path)?;
  Ok(())
}

#[cfg(unix)]
#[op2(stack_trace)]
pub async fn op_fs_chmod_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  mode: u32,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        WRITE_RESOLVED,
        Some("Ende.chmod()"),
      )?;
    check_labelled_chmod(&path, mode)?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  // (Ende only.) See op_fs_open_sync.
  retry_moved_then_async(
    &state,
    &path,
    Recheck::of(WRITE_RESOLVED),
    "Ende.chmod()",
    |real| check_labelled_chmod(real, mode),
    |path| fs.chmod_async(path, mode),
  )
  .await?
  .context_path("chmod", &path)?;
  Ok(())
}

#[cfg(not(unix))]
#[op2(stack_trace)]
pub async fn op_fs_chmod_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  mode: i32,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        WRITE_RESOLVED,
        Some("Ende.chmod()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  // (Ende only.) See op_fs_chmod_sync.
  retry_moved_async(&state, &path, WRITE_RESOLVED, "Ende.chmod()", |path| {
    fs.chmod_async(path, mode)
  })
  .await?
  .context_path("chmod", &path)?;
  Ok(())
}

#[op2(stack_trace)]
pub fn op_fs_chown_sync(
  state: &mut OpState,
  #[string] path: &str,
  uid: Option<u32>,
  gid: Option<u32>,
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      WRITE_RESOLVED,
      Some("Ende.chownSync()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    WRITE_RESOLVED,
    "Ende.chownSync()",
    |path| fs.chown_sync(path, uid, gid),
  )?
  .context_path("chown", &path)?;
  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_chown_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  uid: Option<u32>,
  gid: Option<u32>,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        WRITE_RESOLVED,
        Some("Ende.chown()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  // (Ende only.) See op_fs_open_sync.
  retry_moved_async(&state, &path, WRITE_RESOLVED, "Ende.chown()", |path| {
    fs.chown_async(path, uid, gid)
  })
  .await?
  .context_path("chown", &path)?;
  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_fchmod_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  mode: u32,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  ende_permissions::check_labelled_mode(
    ende_permissions::current_thread_label().as_ref(),
    file.maybe_path(),
    mode,
  )?;
  file.chmod_sync(mode)?;
  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_fchmod_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  mode: u32,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  ende_permissions::check_labelled_mode(
    ende_permissions::current_thread_label().as_ref(),
    file.maybe_path(),
    mode,
  )?;
  file.chmod_async(mode).await?;
  Ok(())
}

#[op2(stack_trace)]
pub fn op_fs_fchown_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  uid: Option<u32>,
  gid: Option<u32>,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  file.chown_sync(uid, gid)?;
  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_fchown_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  uid: Option<u32>,
  gid: Option<u32>,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  file.chown_async(uid, gid).await?;
  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_remove_sync(
  state: &mut OpState,
  #[string] path: &str,
  recursive: bool,
) -> Result<(), FsOpsError> {
  let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
  let path = check_remove(
    permissions,
    Cow::Borrowed(Path::new(path)),
    recursive,
    "Ende.removeSync()",
  )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved_then(
    permissions,
    &path,
    remove_recheck(recursive),
    "Ende.removeSync()",
    |_| Ok(()),
    |path| fs.remove_sync(path, recursive),
  )?
  .context_path("remove", &path)?;

  Ok(())
}

/// The check for a remove. A recursive remove descends into the whole tree,
/// so it must use the strict write check: a deny scope *inside* the
/// requested path has to block the operation. `check_open` uses
/// partial-deny semantics and would let a recursive delete bypass a denied
/// descendant. (Ende only.) The folder holding the path is resolved (see
/// [`WRITE_LEAF_RESOLVED`]), and rules match the path the op gets.
fn check_remove<'a>(
  permissions: &ende_permissions::PermissionsContainer,
  path: Cow<'a, Path>,
  recursive: bool,
  api_name: &str,
) -> Result<CheckedPath<'a>, FsOpsError> {
  Ok(if recursive {
    permissions.check_open_strict(path, WRITE_LEAF_RESOLVED, Some(api_name))?
  } else {
    permissions.check_open(path, WRITE_LEAF_RESOLVED, Some(api_name))?
  })
}

/// How a remove whose path moved is checked where it led. (Ende only.)
fn remove_recheck(recursive: bool) -> Recheck {
  Recheck {
    kind: WRITE_LEAF_RESOLVED,
    strict: recursive,
  }
}

#[op2(stack_trace)]
pub async fn op_fs_remove_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  recursive: bool,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let state = state.borrow();
    let path = check_remove(
      state.borrow::<ende_permissions::PermissionsContainer>(),
      Cow::Owned(PathBuf::from(path)),
      recursive,
      "Ende.remove()",
    )?;

    (state.borrow::<FileSystemRc>().clone(), path)
  };

  // (Ende only.) See op_fs_open_sync.
  retry_moved_then_async(
    &state,
    &path,
    remove_recheck(recursive),
    "Ende.remove()",
    |_| Ok(()),
    |path| fs.remove_async(path, recursive),
  )
  .await?
  .context_path("remove", &path)?;

  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_copy_file_sync(
  state: &mut OpState,
  #[string] from: &str,
  #[string] to: &str,
) -> Result<(), FsOpsError> {
  let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
  let from = permissions.check_open(
    Cow::Borrowed(Path::new(from)),
    OpenAccessKind::Read,
    Some("Ende.copyFileSync()"),
  )?;
  let to = permissions.check_open(
    Cow::Borrowed(Path::new(to)),
    WRITE_RESOLVED,
    Some("Ende.copyFileSync()"),
  )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  let result = retry_moved_pair(
    permissions,
    (&from, Recheck::of(OpenAccessKind::Read)),
    (&to, Recheck::of(WRITE_RESOLVED)),
    "Ende.copyFileSync()",
    |_, _| Ok(()),
    |from, to| fs.copy_file_sync(from, to),
  )?;
  raise_denial(result)?.context_two_path("copy", &from, &to)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_copy_file_async(
  state: Rc<RefCell<OpState>>,
  #[string] from: String,
  #[string] to: String,
) -> Result<(), FsOpsError> {
  let (fs, from, to) = {
    let mut state = state.borrow_mut();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    let from = permissions.check_open(
      Cow::Owned(PathBuf::from(from)),
      OpenAccessKind::Read,
      Some("Ende.copyFile()"),
    )?;
    let to = permissions.check_open(
      Cow::Owned(PathBuf::from(to)),
      WRITE_RESOLVED,
      Some("Ende.copyFile()"),
    )?;
    (state.borrow::<FileSystemRc>().clone(), from, to)
  };
  // (Ende only.) See op_fs_open_sync.
  let result = retry_moved_pair_async(
    &state,
    (&from, Recheck::of(OpenAccessKind::Read)),
    (&to, Recheck::of(WRITE_RESOLVED)),
    "Ende.copyFile()",
    |_, _| Ok(()),
    |from, to| fs.copy_file_async(from, to),
  )
  .await?;
  raise_denial(result)?.context_two_path("copy", &from, &to)?;

  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_stat_sync(
  state: &mut OpState,
  #[string] path: &str,
  #[buffer] stat_out_buf: &mut [u32],
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      READ_RESOLVED,
      Some("Ende.statSync()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  let stat = retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    READ_RESOLVED,
    "Ende.statSync()",
    |path| fs.stat_sync(path),
  )?
  .context_path("stat", &path)?;
  let serializable_stat = SerializableStat::from(stat);
  serializable_stat.write(stat_out_buf);
  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_stat_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
) -> Result<SerializableStat, FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    let path = permissions.check_open(
      Cow::Owned(PathBuf::from(path)),
      READ_RESOLVED,
      Some("Ende.stat()"),
    )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  // (Ende only.) See op_fs_open_sync.
  let stat =
    retry_moved_async(&state, &path, READ_RESOLVED, "Ende.stat()", |path| {
      fs.stat_async(path)
    })
    .await?
    .context_path("stat", &path)?;
  Ok(SerializableStat::from(stat))
}

#[op2(fast, stack_trace)]
pub fn op_fs_lstat_sync(
  state: &mut OpState,
  #[string] path: &str,
  #[buffer] stat_out_buf: &mut [u32],
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      READ_LEAF_RESOLVED,
      Some("Ende.lstatSync()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  let stat = retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    READ_LEAF_RESOLVED,
    "Ende.lstatSync()",
    |path| fs.lstat_sync(path),
  )?
  .context_path("lstat", &path)?;
  let serializable_stat = SerializableStat::from(stat);
  serializable_stat.write(stat_out_buf);
  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_lstat_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
) -> Result<SerializableStat, FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    let path = permissions.check_open(
      Cow::Owned(PathBuf::from(path)),
      READ_LEAF_RESOLVED,
      Some("Ende.lstat()"),
    )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  // (Ende only.) See op_fs_open_sync.
  let stat = retry_moved_async(
    &state,
    &path,
    READ_LEAF_RESOLVED,
    "Ende.lstat()",
    |path| fs.lstat_async(path),
  )
  .await?
  .context_path("lstat", &path)?;
  Ok(SerializableStat::from(stat))
}

#[op2(stack_trace)]
#[string]
pub fn op_fs_realpath_sync(
  state: &mut OpState,
  #[string] path: &str,
) -> Result<String, FsOpsError> {
  let fs = state.borrow::<FileSystemRc>().clone();
  let permissions =
    state.borrow_mut::<ende_permissions::PermissionsContainer>();
  let path = permissions.check_open(
    Cow::Borrowed(Path::new(path)),
    READ_RESOLVED,
    Some("Ende.realPathSync()"),
  )?;
  // (Ende only.) See op_fs_open_sync.
  let resolved_path = retry_moved(
    permissions,
    &path,
    READ_RESOLVED,
    "Ende.realPathSync()",
    |path| fs.realpath_sync(path),
  )?
  .context_path("realpath", &path)?;

  let path_string = path_into_string(resolved_path.into_os_string())?;
  Ok(path_string)
}

#[op2(stack_trace)]
#[string]
pub async fn op_fs_realpath_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
) -> Result<String, FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let fs = state.borrow::<FileSystemRc>().clone();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    let path = permissions.check_open(
      Cow::Owned(PathBuf::from(path)),
      READ_RESOLVED,
      Some("Ende.realPath()"),
    )?;
    (fs, path)
  };
  // (Ende only.) See op_fs_open_sync.
  let resolved_path = retry_moved_async(
    &state,
    &path,
    READ_RESOLVED,
    "Ende.realPath()",
    |path| fs.realpath_async(path),
  )
  .await?
  .context_path("realpath", &path)?;

  let path_string = path_into_string(resolved_path.into_os_string())?;
  Ok(path_string)
}

#[op2(stack_trace)]
pub fn op_fs_read_dir_sync(
  state: &mut OpState,
  #[string] path: &str,
) -> Result<Vec<FsDirEntry>, FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      READ_RESOLVED,
      Some("Ende.readDirSync()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  let entries = retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    READ_RESOLVED,
    "Ende.readDirSync()",
    |path| fs.read_dir_sync(path),
  )?
  .context_path("readdir", &path)?;

  Ok(entries)
}

#[op2(stack_trace)]
pub async fn op_fs_read_dir_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
) -> Result<ResourceId, FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        READ_RESOLVED,
        Some("Ende.readDir()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  // (Ende only.) See op_fs_open_sync.
  let read_dir =
    retry_moved_async(&state, &path, READ_RESOLVED, "Ende.readDir()", |path| {
      fs.read_dir_async(path)
    })
    .await?
    .context_path("readdir", &path)?;

  Ok(
    state
      .borrow_mut()
      .resource_table
      .add(ReadDirResource(read_dir)),
  )
}

#[op2(stack_trace)]
pub async fn op_fs_read_dir_async_next(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
) -> Result<Option<FsDirEntry>, FsOpsError> {
  let resource = {
    let state = state.borrow();
    state.resource_table.get::<ReadDirResource>(rid)?
  };

  resource.0.next().await.map_err(Into::into)
}

#[op2(fast, stack_trace)]
pub fn op_fs_rename_sync(
  state: &mut OpState,
  #[string] oldpath: &str,
  #[string] newpath: &str,
) -> Result<(), FsOpsError> {
  let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
  // Renaming a directory moves everything inside it, so a deny scope below
  // `oldpath` blocks the rename, as for a recursive remove: a write deny,
  // and a read deny too, or the denied files could be read at their new
  // place. Stricter than upstream Deno, which only checks `oldpath` itself.
  // `newpath` needs no read check: what lands there was readable already.
  let oldpath = permissions.check_open_strict(
    Cow::Borrowed(Path::new(oldpath)),
    READ_WRITE_LEAF_RESOLVED,
    Some("Ende.renameSync()"),
  )?;
  let newpath = check_rename_newpath(
    permissions,
    Cow::Borrowed(Path::new(newpath)),
    "Ende.renameSync()",
  )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  let result = retry_moved_pair(
    permissions,
    (&oldpath, RENAME_OLDPATH_RECHECK),
    (&newpath, rename_newpath_recheck()),
    "Ende.renameSync()",
    |_, _| Ok(()),
    |oldpath, newpath| {
      let source =
        rename_source(permissions, oldpath, newpath, "Ende.renameSync()")?;
      fs.rename_sync(oldpath, newpath, &source)
    },
  )?;
  raise_denial(result)?.context_two_path("rename", &oldpath, &newpath)?;

  Ok(())
}

/// On an extension's or a sandbox's thread, a file created with a mode
/// that makes it executable must be in its own folder (see
/// `ende_permissions::check_labelled_mode`). (Ende only.)
fn check_labelled_mode(
  path: &Path,
  options: &OpenOptions,
) -> Result<(), FsOpsError> {
  if let Some(mode) = options.mode
    && (options.create || options.create_new)
  {
    ende_permissions::check_labelled_mode(
      ende_permissions::current_thread_label().as_ref(),
      Some(path),
      mode,
    )?;
  }
  Ok(())
}

/// [`retry_moved`] for an open with `options`: where the path led is also
/// checked by [`check_labelled_mode`] before the second attempt, as the
/// path asked for was before the first. (Ende only.)
fn retry_moved_open<T>(
  permissions: &ende_permissions::PermissionsContainer,
  checked: &CheckedPath,
  options: &OpenOptions,
  access_kind: OpenAccessKind,
  api_name: &str,
  attempt: impl FnMut(&CheckedPath) -> FsResult<T>,
) -> Result<FsResult<T>, FsOpsError> {
  retry_moved_then(
    permissions,
    checked,
    Recheck::of(access_kind),
    api_name,
    |real| check_labelled_mode(real, options),
    attempt,
  )
}

/// (Ende only.) How a path an op got from its check is checked again where
/// it led (see [`retry_moved`]): with the same access kind, and strictly
/// where the first check was strict (see
/// `PermissionsContainer::check_open_strict`).
#[derive(Clone, Copy)]
struct Recheck {
  kind: OpenAccessKind,
  strict: bool,
}

impl Recheck {
  fn of(kind: OpenAccessKind) -> Self {
    Self {
      kind,
      strict: false,
    }
  }

  fn run(
    self,
    permissions: &ende_permissions::PermissionsContainer,
    real: PathBuf,
    checked: &CheckedPath,
    api_name: &str,
  ) -> Result<CheckedPathBuf, PermissionCheckError> {
    if self.strict {
      recheck_moved_strict(permissions, real, checked, self.kind, api_name)
    } else {
      recheck_moved(permissions, real, checked, self.kind, api_name)
    }
  }
}

/// [`retry_moved`], checking where the path led as `recheck` says and then
/// with `then` (an extension's or a sandbox's own checks of the path), as
/// the path asked for was checked before the first attempt. (Ende only.)
fn retry_moved_then<T>(
  permissions: &ende_permissions::PermissionsContainer,
  checked: &CheckedPath,
  recheck: Recheck,
  api_name: &str,
  then: impl FnOnce(&Path) -> Result<(), FsOpsError>,
  mut attempt: impl FnMut(&CheckedPath) -> FsResult<T>,
) -> Result<FsResult<T>, FsOpsError> {
  match attempt(checked) {
    Err(FsError::Moved(real)) => {
      let real = recheck.run(permissions, real, checked, api_name)?;
      then(&real)?;
      Ok(attempt(&real.as_checked_path()))
    }
    result => Ok(result),
  }
}

/// [`retry_moved`] for an async op on `checked`, whose state is `state`.
/// (Ende only.)
async fn retry_moved_async<T, F>(
  state: &Rc<RefCell<OpState>>,
  checked: &CheckedPath<'_>,
  access_kind: OpenAccessKind,
  api_name: &str,
  attempt: impl Fn(CheckedPathBuf) -> F,
) -> Result<FsResult<T>, FsOpsError>
where
  F: Future<Output = FsResult<T>>,
{
  retry_moved_then_async(
    state,
    checked,
    Recheck::of(access_kind),
    api_name,
    |_| Ok(()),
    attempt,
  )
  .await
}

/// [`retry_moved_then`] for an async op on `checked`, whose state is
/// `state`. (Ende only.)
async fn retry_moved_then_async<T, F>(
  state: &Rc<RefCell<OpState>>,
  checked: &CheckedPath<'_>,
  recheck: Recheck,
  api_name: &str,
  then: impl FnOnce(&Path) -> Result<(), FsOpsError>,
  attempt: impl Fn(CheckedPathBuf) -> F,
) -> Result<FsResult<T>, FsOpsError>
where
  F: Future<Output = FsResult<T>>,
{
  match attempt(checked.as_owned()).await {
    Err(FsError::Moved(real)) => {
      let real = recheck.run(
        state
          .borrow()
          .borrow::<ende_permissions::PermissionsContainer>(),
        real,
        checked,
        api_name,
      )?;
      then(&real)?;
      Ok(attempt(real).await)
    }
    result => Ok(result),
  }
}

/// [`retry_moved_then`] for an op on two checked paths, `from` and `to`:
/// where the first ([`FsError::Moved`]) or the second
/// ([`FsError::DestinationMoved`]) led is checked again as its `Recheck`
/// says, then both with `then`, and the op is tried once more; each path
/// is checked again at most once. (Ende only.)
fn retry_moved_pair<T>(
  permissions: &ende_permissions::PermissionsContainer,
  (from, from_recheck): (&CheckedPath, Recheck),
  (to, to_recheck): (&CheckedPath, Recheck),
  api_name: &str,
  mut then: impl FnMut(&Path, &Path) -> Result<(), FsOpsError>,
  mut attempt: impl FnMut(&CheckedPath, &CheckedPath) -> FsResult<T>,
) -> Result<FsResult<T>, FsOpsError> {
  let mut from_real: Option<CheckedPathBuf> = None;
  let mut to_real: Option<CheckedPathBuf> = None;
  loop {
    let from_now = from_real.as_ref().map(CheckedPathBuf::as_checked_path);
    let to_now = to_real.as_ref().map(CheckedPathBuf::as_checked_path);
    match attempt(
      from_now.as_ref().unwrap_or(from),
      to_now.as_ref().unwrap_or(to),
    ) {
      Err(FsError::Moved(real)) if from_real.is_none() => {
        from_real =
          Some(from_recheck.run(permissions, real, from, api_name)?);
      }
      Err(FsError::DestinationMoved(real)) if to_real.is_none() => {
        to_real = Some(to_recheck.run(permissions, real, to, api_name)?);
      }
      result => return Ok(result),
    }
    then(
      from_real.as_deref().unwrap_or(from),
      to_real.as_deref().unwrap_or(to),
    )?;
  }
}

/// [`retry_moved_pair`] for an async op, whose state is `state`. (Ende
/// only.)
async fn retry_moved_pair_async<T, F>(
  state: &Rc<RefCell<OpState>>,
  (from, from_recheck): (&CheckedPath<'_>, Recheck),
  (to, to_recheck): (&CheckedPath<'_>, Recheck),
  api_name: &str,
  mut then: impl FnMut(&Path, &Path) -> Result<(), FsOpsError>,
  attempt: impl Fn(CheckedPathBuf, CheckedPathBuf) -> F,
) -> Result<FsResult<T>, FsOpsError>
where
  F: Future<Output = FsResult<T>>,
{
  let mut from_now = from.as_owned();
  let mut to_now = to.as_owned();
  let (mut from_rechecked, mut to_rechecked) = (false, false);
  loop {
    let result = attempt(from_now.clone(), to_now.clone()).await;
    let state = state.borrow();
    let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
    match result {
      Err(FsError::Moved(real)) if !from_rechecked => {
        from_rechecked = true;
        from_now = from_recheck.run(permissions, real, from, api_name)?;
      }
      Err(FsError::DestinationMoved(real)) if !to_rechecked => {
        to_rechecked = true;
        to_now = to_recheck.run(permissions, real, to, api_name)?;
      }
      result => return Ok(result),
    }
    then(&from_now, &to_now)?;
  }
}

/// An op's result, with a denial its file system gave (an extension's or a
/// sandbox's copy of an executable out of its own folder: see
/// `RealFs::copy_file_sync`; or its move of a link: see [`source_link`] and
/// [`rename_source`])
/// raised as itself, not as the op failing. (Ende only.)
fn raise_denial(result: FsResult<()>) -> Result<FsResult<()>, FsOpsError> {
  match result {
    Err(FsError::PermissionCheck(err)) => Err(err.into()),
    result => Ok(result),
  }
}

/// What a rename or link of `from` to `to` must find at `from` (see
/// [`SourceLink`]). (Ende only.) On an extension's or a sandbox's thread a
/// symlink there is checked as a read and write of where it will lead
/// from `to`'s folder: the op may put it at a name a grant follows (a
/// grant naming a link holds where that link leads now), and the grant
/// would then reach there. Its path is judged where it lives, so this is
/// what keeps a link to a file outside the grants from moving in. Run on
/// the thread asking, whose grants these are. On Windows a junction is
/// such a link too (to a folder).
#[cfg(any(unix, windows))]
fn source_link(
  permissions: &ende_permissions::PermissionsContainer,
  from: &CheckedPath,
  to: &CheckedPath,
  api_name: &str,
) -> FsResult<SourceLink> {
  let label = ende_permissions::current_thread_label().filter(|_| {
    crate::verified::applies_by_name(from)
      && crate::verified::applies_by_name(to)
  });
  let Some(label) = label else {
    return Ok(SourceLink::Any);
  };
  let Some(target) = crate::verified::source_link_target(from)? else {
    return Ok(SourceLink::NotALink);
  };
  check_link_target(permissions, &label, &target, from, to, api_name)?;
  Ok(SourceLink::To(target))
}

/// Checks the link `target` (as stored in the link `from`, which the
/// thread of `label`, an extension's or a sandbox's, moves or links to
/// `to`) where it will lead from `to`'s folder, as a read and write,
/// against `permissions`, the thread's own; and refuses it if it leads to
/// a folder. (Ende only.) As a read *and* a write: the grant that ends up
/// following the link may be used for either, so a thread whose grants
/// are write-only (or read-only) can't move or link any symlink. Not to a
/// folder: what that folder holds isn't checked, and a grant's path may
/// go on from it with `..`. Nor one whose target doesn't say where it
/// leads (see [`target_is_placed`]).
#[cfg(any(unix, windows))]
pub(crate) fn check_link_target(
  permissions: &ende_permissions::PermissionsContainer,
  label: &ende_permissions::ThreadLabel,
  target: &Path,
  from: &Path,
  to: &Path,
  api_name: &str,
) -> Result<(), PermissionCheckError> {
  if !target_is_placed(target) {
    return Err(ende_permissions::labelled_move_denial(
      label,
      from,
      to,
      &format!(
        "its target (\"{}\") doesn't say where it leads on a drive (only a relative one, or one from a drive's root, is moved)",
        target.display()
      ),
    ));
  }
  let leads_to =
    crate::verified::resolve_now(&to.parent().unwrap_or(to).join(target));
  permissions.check_open_blind(
    Cow::Borrowed(&leads_to),
    OpenAccessKind::ReadWrite,
    &from.display().to_string(),
    Some(api_name),
  )?;
  if crate::verified::is_folder(&leads_to) {
    return Err(ende_permissions::labelled_move_denial(
      label,
      from,
      to,
      &format!("it is a link to a folder (\"{}\")", target.display()),
    ));
  }
  Ok(())
}

/// Checks a rename of `from` to `to` on the thread of `label`, an
/// extension's or a sandbox's, as a move of all it carries: nothing that
/// configures or holds the app (`ende_permissions::check_labelled_rename`),
/// a symlink at `from` where it will lead from `to`'s folder (see
/// [`check_link_target`]), and every symlink in a folder at `from`, at any
/// depth, where it will lead from its new place (see [`check_held_links`]).
/// `link_target` reads what is at `from` as the act will find it. Returns
/// what the act must find there (see [`SourceLink`]): a folder only while
/// no labelled move that can carry a link into it has been made since it
/// was walked. (Ende only.)
#[cfg(any(unix, windows))]
pub(crate) fn check_moved_source(
  permissions: &ende_permissions::PermissionsContainer,
  label: &ende_permissions::ThreadLabel,
  from: &Path,
  to: &Path,
  api_name: &str,
  link_target: impl FnOnce() -> FsResult<Option<PathBuf>>,
) -> FsResult<SourceLink> {
  let seen = crate::verified::labelled_moves();
  if let Some(links) =
    ende_permissions::check_labelled_rename(Some(label), from, to)?
  {
    check_held_links(permissions, label, &links, from, to, api_name)?;
    return Ok(SourceLink::Folder(seen));
  }
  let Some(target) = link_target()? else {
    return Ok(SourceLink::File);
  };
  check_link_target(permissions, label, &target, from, to, api_name)?;
  Ok(SourceLink::To(target))
}

/// Checks each symlink in the folder `from` (`links`, see
/// `ende_permissions::check_labelled_rename`), which a rename on the thread
/// of `label` moves to `to`, as a read and write of where it will lead
/// from its new place (see [`held_link_leads_to`]), as
/// [`check_link_target`] checks a moved link: the folder may land on a
/// path a grant follows, and the grant would then reach there. And, as
/// there, none may lead to a folder from there (the walk refused links to
/// folders from where they are now). A denial names the link and its
/// target. (Ende only.)
#[cfg(any(unix, windows))]
fn check_held_links(
  permissions: &ende_permissions::PermissionsContainer,
  label: &ende_permissions::ThreadLabel,
  links: &[ende_permissions::HeldLink],
  from: &Path,
  to: &Path,
  api_name: &str,
) -> Result<(), PermissionCheckError> {
  for link in links {
    let held = from.join(&link.within);
    let denial = |why: &str| {
      ende_permissions::labelled_move_denial(
        label,
        from,
        to,
        &format!(
          "it holds \"{}\", a link to \"{}\", which from there would lead {why}",
          held.display(),
          link.target.display()
        ),
      )
    };
    if !target_is_placed(&link.target) {
      return Err(denial(
        "where Ende can't tell (only a relative target, or one from a drive's root, is moved)",
      ));
    }
    let leads_to = crate::verified::resolve_now(&held_link_leads_to(to, link));
    permissions
      .check_open_blind(
        Cow::Borrowed(&leads_to),
        OpenAccessKind::ReadWrite,
        &held.display().to_string(),
        Some(api_name),
      )
      .map_err(|err| match err {
        PermissionCheckError::PermissionDenied(_) => {
          denial("where it may not read and write")
        }
        err => err,
      })?;
    if crate::verified::is_folder(&leads_to) {
      return Err(denial("to a folder"));
    }
  }
  Ok(())
}

/// Whether a link's stored `target` says where it leads: from the link's
/// folder (relative), or from the root (absolute; on Windows a drive's,
/// `C:\` or `\\?\C:\`). (Ende only.) Windows: a target with a root but no
/// drive (`\x`, or a system path read as stored, such as `\Device\...` or
/// `\GLOBAL??\...`) or a drive but no root (`C:x`, from that drive's
/// current folder) leads where [`check_link_target`] and
/// [`held_link_leads_to`] can't place it; a share (`\\server\share`,
/// `\\?\UNC\...`) or a device (`\\.\pipe\...`, `\\?\GLOBALROOT\...`, a
/// volume GUID) would be opened to place it, contacting a server or a
/// pipe just to judge a link. A sandbox or extension doesn't move such a
/// link.
#[cfg(any(unix, windows))]
fn target_is_placed(target: &Path) -> bool {
  use std::path::Component;
  #[cfg(windows)]
  use std::path::Prefix;

  let mut parts = target.components();
  match parts.next() {
    #[cfg(windows)]
    Some(Component::Prefix(prefix)) => {
      matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        && parts.next() == Some(Component::RootDir)
    }
    #[cfg(not(windows))]
    Some(Component::Prefix(_)) => false,
    Some(Component::RootDir) => cfg!(unix),
    _ => true,
  }
}

/// Where `link`, in a folder a rename moves to `to`, will lead from its new
/// place, before resolving: a relative target climbs the folder's own
/// folders by name (they move with it, and none is a symlink: see
/// `ende_permissions::check_labelled_rename`), then goes on from `to`'s
/// folder. An absolute target (as a junction's always is) leads where it
/// says; see [`target_is_placed`] for the others. (Ende only.)
#[cfg(any(unix, windows))]
fn held_link_leads_to(to: &Path, link: &ende_permissions::HeldLink) -> PathBuf {
  use std::path::Component;

  if matches!(
    link.target.components().next(),
    Some(Component::Prefix(_) | Component::RootDir)
  ) {
    return to.join(&link.target);
  }
  let mut inside = link.within.parent().map(PathBuf::from).unwrap_or_default();
  let mut parts = link.target.components();
  while let Some(part) = parts.next() {
    match part {
      Component::ParentDir => {
        if inside.pop() {
          continue;
        }
        return to.parent().unwrap_or(to).join(parts.as_path());
      }
      Component::Normal(name) => inside.push(name),
      _ => {}
    }
  }
  to.join(inside)
}

/// Elsewhere: links aren't verified there (see `verified`).
#[cfg(not(any(unix, windows)))]
fn source_link(
  _permissions: &ende_permissions::PermissionsContainer,
  _from: &CheckedPath,
  _to: &CheckedPath,
  _api_name: &str,
) -> FsResult<SourceLink> {
  Ok(SourceLink::Any)
}

/// What a rename of `from` to `to` must find at `from` (see
/// [`SourceLink`]). (Ende only.) On an extension's or a sandbox's thread
/// it is checked as a move of everything `from` holds first: `to`
/// strictly too (a denied path inside it denies it, as for `from`; see
/// [`check_rename_newpath`]), and see [`check_moved_source`]. The app's
/// own rename keeps upstream's check of `to` alone: it may move what it
/// may write anyway, and Deno does the same. Run on the thread asking,
/// whose grants these are.
fn rename_source(
  permissions: &ende_permissions::PermissionsContainer,
  from: &CheckedPath,
  to: &CheckedPath,
  api_name: &str,
) -> FsResult<SourceLink> {
  let Some(label) = ende_permissions::current_thread_label() else {
    return Ok(SourceLink::Any);
  };
  #[cfg(any(unix, windows))]
  if crate::verified::applies_by_name(from)
    && crate::verified::applies_by_name(to)
  {
    return check_moved_source(permissions, &label, from, to, api_name, || {
      crate::verified::source_link_target(from)
    });
  }
  #[cfg(not(any(unix, windows)))]
  let _ = (permissions, api_name);
  ende_permissions::check_labelled_rename(Some(&label), from, to)?;
  Ok(SourceLink::Any)
}

/// [`source_link`] for an async op, whose state is `state`. (Ende only.)
fn source_link_async(
  state: &Rc<RefCell<OpState>>,
  from: &CheckedPathBuf,
  to: &CheckedPathBuf,
  api_name: &str,
) -> FsResult<SourceLink> {
  source_link(
    state
      .borrow()
      .borrow::<ende_permissions::PermissionsContainer>(),
    &from.as_checked_path(),
    &to.as_checked_path(),
    api_name,
  )
}

/// The check of a rename's `newpath`: strict on an extension's or a
/// sandbox's thread (see [`rename_source`]). (Ende only.)
fn check_rename_newpath<'a>(
  permissions: &ende_permissions::PermissionsContainer,
  newpath: Cow<'a, Path>,
  api_name: &str,
) -> Result<CheckedPath<'a>, FsOpsError> {
  Ok(if ende_permissions::current_thread_label().is_some() {
    permissions.check_open_strict(
      newpath,
      WRITE_LEAF_RESOLVED,
      Some(api_name),
    )?
  } else {
    permissions.check_open(newpath, WRITE_LEAF_RESOLVED, Some(api_name))?
  })
}

/// How a rename's `oldpath` that moved is checked where it led: strictly,
/// as at first. (Ende only.)
const RENAME_OLDPATH_RECHECK: Recheck = Recheck {
  kind: READ_WRITE_LEAF_RESOLVED,
  strict: true,
};

/// How a rename's `newpath` that moved is checked where it led: as at
/// first (see [`check_rename_newpath`]). (Ende only.)
fn rename_newpath_recheck() -> Recheck {
  Recheck {
    kind: WRITE_LEAF_RESOLVED,
    strict: ende_permissions::current_thread_label().is_some(),
  }
}

#[op2(stack_trace)]
pub async fn op_fs_rename_async(
  state: Rc<RefCell<OpState>>,
  #[string] oldpath: String,
  #[string] newpath: String,
) -> Result<(), FsOpsError> {
  let (fs, oldpath, newpath) = {
    let state = state.borrow();
    let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
    // See op_fs_rename_sync: a deny scope below `oldpath` blocks the rename.
    let oldpath = permissions.check_open_strict(
      Cow::Owned(PathBuf::from(oldpath)),
      READ_WRITE_LEAF_RESOLVED,
      Some("Ende.rename()"),
    )?;
    let newpath = check_rename_newpath(
      permissions,
      Cow::Owned(PathBuf::from(newpath)),
      "Ende.rename()",
    )?;
    (state.borrow::<FileSystemRc>().clone(), oldpath, newpath)
  };

  // (Ende only.) See op_fs_open_sync.
  let result = retry_moved_pair_async(
    &state,
    (&oldpath, RENAME_OLDPATH_RECHECK),
    (&newpath, rename_newpath_recheck()),
    "Ende.rename()",
    |_, _| Ok(()),
    |oldpath, newpath| {
      let source = rename_source(
        state
          .borrow()
          .borrow::<ende_permissions::PermissionsContainer>(),
        &oldpath.as_checked_path(),
        &newpath.as_checked_path(),
        "Ende.rename()",
      );
      let fs = fs.clone();
      async move { fs.rename_async(oldpath, newpath, source?).await }
    },
  )
  .await?;
  raise_denial(result)?.context_two_path("rename", &oldpath, &newpath)?;

  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_link_sync(
  state: &mut OpState,
  #[string] oldpath: &str,
  #[string] newpath: &str,
) -> Result<(), FsOpsError> {
  let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
  let oldpath = permissions.check_open(
    Cow::Borrowed(Path::new(oldpath)),
    READ_WRITE_LEAF_RESOLVED,
    Some("Ende.linkSync()"),
  )?;
  let newpath = permissions.check_open(
    Cow::Borrowed(Path::new(newpath)),
    WRITE_LEAF_RESOLVED,
    Some("Ende.linkSync()"),
  )?;
  check_labelled_link(&oldpath, &newpath)?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  let result = retry_moved_pair(
    permissions,
    (&oldpath, Recheck::of(READ_WRITE_LEAF_RESOLVED)),
    (&newpath, Recheck::of(WRITE_LEAF_RESOLVED)),
    "Ende.linkSync()",
    check_labelled_link,
    |oldpath, newpath| {
      let source =
        source_link(permissions, oldpath, newpath, "Ende.linkSync()")?;
      fs.link_sync(oldpath, newpath, &source)
    },
  )?;
  raise_denial(result)?.context_two_path("link", &oldpath, &newpath)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_link_async(
  state: Rc<RefCell<OpState>>,
  #[string] oldpath: String,
  #[string] newpath: String,
) -> Result<(), FsOpsError> {
  let (fs, oldpath, newpath) = {
    let state = state.borrow();
    let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
    let oldpath = permissions.check_open(
      Cow::Owned(PathBuf::from(oldpath)),
      READ_WRITE_LEAF_RESOLVED,
      Some("Ende.link()"),
    )?;
    let newpath = permissions.check_open(
      Cow::Owned(PathBuf::from(newpath)),
      WRITE_LEAF_RESOLVED,
      Some("Ende.link()"),
    )?;
    check_labelled_link(&oldpath, &newpath)?;
    (state.borrow::<FileSystemRc>().clone(), oldpath, newpath)
  };

  // (Ende only.) See op_fs_open_sync.
  let result = retry_moved_pair_async(
    &state,
    (&oldpath, Recheck::of(READ_WRITE_LEAF_RESOLVED)),
    (&newpath, Recheck::of(WRITE_LEAF_RESOLVED)),
    "Ende.link()",
    check_labelled_link,
    |oldpath, newpath| {
      let source = source_link_async(&state, &oldpath, &newpath, "Ende.link()");
      let fs = fs.clone();
      async move { fs.link_async(oldpath, newpath, source?).await }
    },
  )
  .await?;
  raise_denial(result)?.context_two_path("link", &oldpath, &newpath)?;

  Ok(())
}

/// On an extension's or a sandbox's thread, a hard link is checked as
/// `ende_permissions::check_labelled_link` says. (Ende only.)
fn check_labelled_link(
  oldpath: &Path,
  newpath: &Path,
) -> Result<(), FsOpsError> {
  ende_permissions::check_labelled_link(
    ende_permissions::current_thread_label().as_ref(),
    oldpath,
    newpath,
  )?;
  Ok(())
}

// Symlink permissions cannot be path-scoped. A symlink's target (`oldpath`) is
// just a string stored in the link: it may be relative, absolute, or not yet
// exist, and it is only resolved when the link is later traversed. There is no
// concrete path to validate against an allow-list at creation time, so we
// require unscoped read+write rather than give a false sense of containment.
// The generic "Requires write access" message does not convey that scoping is
// the problem, so we replace it with a clearer one.
fn check_symlink_permissions(
  permissions: &ende_permissions::PermissionsContainer,
  api_name: &str,
) -> Result<(), FsOpsError> {
  permissions
    .check_write_all(api_name)
    .and_then(|()| permissions.check_read_all(api_name))
    .map_err(|err| {
      let err = match err {
        PermissionCheckError::PermissionDenied(mut denied)
          if denied.custom_message.is_none() =>
        {
          denied.custom_message = Some(format!(
            "{api_name} requires unscoped --allow-read and --allow-write permissions; path-scoped grants (e.g. --allow-write=<path>) are not supported because a symlink's target is only resolved when the link is traversed"
          ));
          PermissionCheckError::PermissionDenied(denied)
        }
        other => other,
      };
      FsOpsErrorKind::Permission(err).into_box()
    })
}

/// The new link's own path, checked as any path made in a folder is (see
/// [`WRITE_LEAF_RESOLVED`]): so a deny rule there applies, and the link is
/// made in the folder the check matched rules against. (Ende only.)
fn check_symlink_newpath<'a>(
  permissions: &ende_permissions::PermissionsContainer,
  newpath: &'a Path,
  api_name: &str,
) -> Result<CheckedPath<'a>, FsOpsError> {
  Ok(permissions.check_open(
    Cow::Borrowed(newpath),
    WRITE_LEAF_RESOLVED,
    Some(api_name),
  )?)
}

#[op2(stack_trace)]
pub fn op_fs_symlink_sync(
  state: &mut OpState,
  #[string] oldpath: &str,
  #[string] newpath: &str,
  #[serde] file_type: Option<FsFileType>,
) -> Result<(), FsOpsError> {
  let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
  check_symlink_permissions(permissions, "Ende.symlinkSync()")?;

  // PERMISSIONS: ok because we verified --allow-write and --allow-read above
  let oldpath = CheckedPath::unsafe_new(Cow::Borrowed(Path::new(oldpath)));
  let newpath = check_symlink_newpath(
    permissions,
    Path::new(newpath),
    "Ende.symlinkSync()",
  )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved(
    permissions,
    &newpath,
    WRITE_LEAF_RESOLVED,
    "Ende.symlinkSync()",
    |newpath| fs.symlink_sync(&oldpath, newpath, file_type),
  )?
  .context_two_path("symlink", &oldpath, &newpath)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_symlink_async(
  state: Rc<RefCell<OpState>>,
  #[string] oldpath: String,
  #[string] newpath: String,
  #[serde] file_type: Option<FsFileType>,
) -> Result<(), FsOpsError> {
  let (fs, newpath) = {
    let state = state.borrow();
    let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
    check_symlink_permissions(permissions, "Ende.symlink()")?;
    let newpath = check_symlink_newpath(
      permissions,
      Path::new(&newpath),
      "Ende.symlink()",
    )?
    .into_owned();
    (state.borrow::<FileSystemRc>().clone(), newpath)
  };

  // PERMISSIONS: ok because we verified --allow-write and --allow-read above
  let oldpath = CheckedPathBuf::unsafe_new(PathBuf::from(&oldpath));

  // (Ende only.) See op_fs_open_sync.
  retry_moved_async(
    &state,
    &newpath.as_checked_path(),
    WRITE_LEAF_RESOLVED,
    "Ende.symlink()",
    |newpath| fs.symlink_async(oldpath.clone(), newpath, file_type),
  )
  .await?
  .context_two_path(
    "symlink",
    oldpath.as_checked_path(),
    newpath.as_checked_path(),
  )?;

  Ok(())
}

#[op2(stack_trace)]
#[string]
pub fn op_fs_read_link_sync(
  state: &mut OpState,
  #[string] path: &str,
) -> Result<String, FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      READ_LEAF_RESOLVED,
      Some("Ende.readLink()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();

  // (Ende only.) See op_fs_open_sync.
  let target = retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    READ_LEAF_RESOLVED,
    "Ende.readLink()",
    |path| fs.read_link_sync(path),
  )?
  .context_path("readlink", &path)?;
  let target_string = path_into_string(target.into_os_string())?;
  Ok(target_string)
}

#[op2(stack_trace)]
#[string]
pub async fn op_fs_read_link_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
) -> Result<String, FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        READ_LEAF_RESOLVED,
        Some("Ende.readLink()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  // (Ende only.) See op_fs_open_sync.
  let target = retry_moved_async(
    &state,
    &path,
    READ_LEAF_RESOLVED,
    "Ende.readLink()",
    |path| fs.read_link_async(path),
  )
  .await?
  .context_path("readlink", &path)?;
  let target_string = path_into_string(target.into_os_string())?;
  Ok(target_string)
}

#[op2(fast, stack_trace)]
pub fn op_fs_truncate_sync(
  state: &mut OpState,
  #[string] path: &str,
  #[number] len: u64,
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      WRITE_LEAF_RESOLVED,
      Some("Ende.truncateSync()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    WRITE_LEAF_RESOLVED,
    "Ende.truncateSync()",
    |path| fs.truncate_sync(path, len),
  )?
  .context_path("truncate", &path)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_truncate_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  #[number] len: u64,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        WRITE_LEAF_RESOLVED,
        Some("Ende.truncate()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  // (Ende only.) See op_fs_open_sync.
  retry_moved_async(
    &state,
    &path,
    WRITE_LEAF_RESOLVED,
    "Ende.truncate()",
    |path| fs.truncate_async(path, len),
  )
  .await?
  .context_path("truncate", &path)?;

  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_utime_sync(
  state: &mut OpState,
  #[string] path: &str,
  #[number] atime_secs: i64,
  #[smi] atime_nanos: u32,
  #[number] mtime_secs: i64,
  #[smi] mtime_nanos: u32,
) -> Result<(), FsOpsError> {
  let path = state
    .borrow_mut::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(Path::new(path)),
      WRITE_RESOLVED,
      Some("Ende.utime()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  // (Ende only.) See op_fs_open_sync.
  retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    WRITE_RESOLVED,
    "Ende.utime()",
    |path| {
      fs.utime_sync(path, atime_secs, atime_nanos, mtime_secs, mtime_nanos)
    },
  )?
  .context_path("utime", &path)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_utime_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  #[number] atime_secs: i64,
  #[smi] atime_nanos: u32,
  #[number] mtime_secs: i64,
  #[smi] mtime_nanos: u32,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        WRITE_RESOLVED,
        Some("Ende.utime()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  // (Ende only.) See op_fs_open_sync.
  retry_moved_async(&state, &path, WRITE_RESOLVED, "Ende.utime()", |path| {
    fs.utime_async(path, atime_secs, atime_nanos, mtime_secs, mtime_nanos)
  })
  .await?
  .context_path("utime", &path)?;

  Ok(())
}

#[op2(stack_trace)]
#[string]
pub fn op_fs_make_temp_dir_sync(
  state: &mut OpState,
  #[string] dir_arg: Option<String>,
  #[string] prefix: Option<String>,
  #[string] suffix: Option<String>,
) -> Result<String, FsOpsError> {
  let (dir, fs) =
    make_temp_check_sync(state, dir_arg.as_deref(), "Ende.makeTempDirSync()")?;

  let mut rng = thread_rng();

  const MAX_TRIES: u32 = 10;
  for _ in 0..MAX_TRIES {
    let path = tmp_name(&mut rng, &dir, prefix.as_deref(), suffix.as_deref())?;
    let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
    let checked = make_temp_check_name(
      permissions,
      &path,
      dir_arg.is_none(),
      WRITE_LEAF_RESOLVED,
      "Ende.makeTempDirSync()",
    )?;
    // (Ende only.) See op_fs_open_sync.
    match retry_moved(
      permissions,
      &checked,
      WRITE_LEAF_RESOLVED,
      "Ende.makeTempDirSync()",
      |checked| fs.mkdir_sync(checked, false, Some(0o700)),
    )? {
      Ok(_) => {
        // PERMISSIONS: ensure the absolute path is not leaked
        let path = strip_dir_prefix(&dir, dir_arg.as_deref(), path)?;
        return path_into_string(path.into_os_string());
      }
      Err(FsError::Io(ref e)) if e.kind() == io::ErrorKind::AlreadyExists => {
        continue;
      }
      Err(e) => return Err(e).context("tmpdir"),
    }
  }

  Err(FsError::Io(io::Error::new(
    io::ErrorKind::AlreadyExists,
    "too many temp dirs exist",
  )))
  .context("tmpdir")
}

#[op2(stack_trace)]
#[string]
pub async fn op_fs_make_temp_dir_async(
  state: Rc<RefCell<OpState>>,
  #[string] dir_arg: Option<String>,
  #[string] prefix: Option<String>,
  #[string] suffix: Option<String>,
) -> Result<String, FsOpsError> {
  let (dir, fs) = make_temp_check_async(
    state.clone(),
    dir_arg.as_deref(),
    "Ende.makeTempDir()",
  )?;

  let mut rng = thread_rng();

  const MAX_TRIES: u32 = 10;
  for _ in 0..MAX_TRIES {
    let path = tmp_name(&mut rng, &dir, prefix.as_deref(), suffix.as_deref())?;
    let checked = make_temp_check_name(
      state
        .borrow()
        .borrow::<ende_permissions::PermissionsContainer>(),
      &path,
      dir_arg.is_none(),
      WRITE_LEAF_RESOLVED,
      "Ende.makeTempDir()",
    )?
    .into_owned();
    // (Ende only.) See op_fs_open_sync.
    let result = retry_moved_async(
      &state,
      &checked.as_checked_path(),
      WRITE_LEAF_RESOLVED,
      "Ende.makeTempDir()",
      |checked| fs.mkdir_async(checked, false, Some(0o700)),
    )
    .await?;
    match result {
      Ok(_) => {
        // PERMISSIONS: ensure the absolute path is not leaked
        let path = strip_dir_prefix(&dir, dir_arg.as_deref(), path)?;
        return path_into_string(path.into_os_string());
      }
      Err(FsError::Io(ref e)) if e.kind() == io::ErrorKind::AlreadyExists => {
        continue;
      }
      Err(e) => return Err(e).context("tmpdir"),
    }
  }

  Err(FsError::Io(io::Error::new(
    io::ErrorKind::AlreadyExists,
    "too many temp dirs exist",
  )))
  .context("tmpdir")
}

#[op2(stack_trace)]
#[string]
pub fn op_fs_make_temp_file_sync(
  state: &mut OpState,
  #[string] dir_arg: Option<String>,
  #[string] prefix: Option<String>,
  #[string] suffix: Option<String>,
) -> Result<String, FsOpsError> {
  let (dir, fs) =
    make_temp_check_sync(state, dir_arg.as_deref(), "Ende.makeTempFileSync()")?;

  let open_opts = OpenOptions {
    write: true,
    create_new: true,
    mode: Some(0o600),
    ..Default::default()
  };

  let mut rng = thread_rng();
  const MAX_TRIES: u32 = 10;
  for _ in 0..MAX_TRIES {
    let path = tmp_name(&mut rng, &dir, prefix.as_deref(), suffix.as_deref())?;
    let permissions = state.borrow::<ende_permissions::PermissionsContainer>();
    let checked = make_temp_check_name(
      permissions,
      &path,
      dir_arg.is_none(),
      OpenAccessKind::Write,
      "Ende.makeTempFileSync()",
    )?;
    // (Ende only.) See op_fs_open_sync.
    match retry_moved(
      permissions,
      &checked,
      OpenAccessKind::Write,
      "Ende.makeTempFileSync()",
      |checked| fs.open_sync(checked, open_opts),
    )? {
      Ok(_) => {
        // PERMISSIONS: ensure the absolute path is not leaked
        let path = strip_dir_prefix(&dir, dir_arg.as_deref(), path)?;
        return path_into_string(path.into_os_string());
      }
      Err(FsError::Io(ref e)) if e.kind() == io::ErrorKind::AlreadyExists => {
        continue;
      }
      Err(e) => return Err(e).context("tmpfile"),
    }
  }

  Err(FsError::Io(io::Error::new(
    io::ErrorKind::AlreadyExists,
    "too many temp files exist",
  )))
  .context("tmpfile")
}

#[op2(stack_trace)]
#[string]
pub async fn op_fs_make_temp_file_async(
  state: Rc<RefCell<OpState>>,
  #[string] dir_arg: Option<String>,
  #[string] prefix: Option<String>,
  #[string] suffix: Option<String>,
) -> Result<String, FsOpsError> {
  let (dir, fs) = make_temp_check_async(
    state.clone(),
    dir_arg.as_deref(),
    "Ende.makeTempFile()",
  )?;

  let open_opts = OpenOptions {
    write: true,
    create_new: true,
    mode: Some(0o600),
    ..Default::default()
  };

  let mut rng = thread_rng();

  const MAX_TRIES: u32 = 10;
  for _ in 0..MAX_TRIES {
    let path = tmp_name(&mut rng, &dir, prefix.as_deref(), suffix.as_deref())?;
    let checked = make_temp_check_name(
      state
        .borrow()
        .borrow::<ende_permissions::PermissionsContainer>(),
      &path,
      dir_arg.is_none(),
      OpenAccessKind::Write,
      "Ende.makeTempFile()",
    )?
    .into_owned();
    let result = match fs.clone().open_async(checked.clone(), open_opts).await {
      // (Ende only.) See op_fs_open_sync.
      Err(FsError::Moved(real)) => {
        let real = recheck_moved(
          state
            .borrow()
            .borrow::<ende_permissions::PermissionsContainer>(),
          real,
          &checked.as_checked_path(),
          OpenAccessKind::Write,
          "Ende.makeTempFile()",
        )?;
        fs.clone().open_async(real, open_opts).await
      }
      result => result,
    };
    match result {
      Ok(_) => {
        // PERMISSIONS: ensure the absolute path is not leaked
        let path = strip_dir_prefix(&dir, dir_arg.as_deref(), path)?;
        return path_into_string(path.into_os_string());
      }
      Err(FsError::Io(ref e)) if e.kind() == io::ErrorKind::AlreadyExists => {
        continue;
      }
      Err(e) => return Err(e).context("tmpfile"),
    }
  }
  Err(FsError::Io(io::Error::new(
    io::ErrorKind::AlreadyExists,
    "too many temp files exist",
  )))
  .context("tmpfile")
}

fn strip_dir_prefix(
  resolved_dir: &Path,
  dir_arg: Option<&str>,
  result_path: PathBuf,
) -> Result<PathBuf, StripPrefixError> {
  if resolved_dir.is_absolute() {
    match &dir_arg {
      Some(dir_arg) => {
        Ok(Path::new(dir_arg).join(result_path.strip_prefix(resolved_dir)?))
      }
      None => Ok(result_path),
    }
  } else {
    Ok(result_path)
  }
}

/// Checks `path`, a temp file's or folder's name in a folder
/// `make_temp_check_*` checked, by its own name (blind when the folder is
/// the temp dir): so it is created where that check resolved it (see
/// `verified`), not in a folder swapped in since, and a sandbox may not
/// create a code file outside its own folder. `kind`: as the op that makes
/// it checks a path. (Ende only.)
fn make_temp_check_name<'a>(
  permissions: &ende_permissions::PermissionsContainer,
  path: &'a Path,
  blind: bool,
  kind: OpenAccessKind,
  api_name: &str,
) -> Result<CheckedPath<'a>, FsOpsError> {
  let path = Cow::Borrowed(path);
  Ok(if blind {
    permissions.check_open_blind(path, kind, "TMP", Some(api_name))?
  } else {
    permissions.check_open(path, kind, Some(api_name))?
  })
}

fn make_temp_check_sync<'a>(
  state: &mut OpState,
  dir: Option<&'a str>,
  api_name: &str,
) -> Result<(CheckedPath<'a>, FileSystemRc), FsOpsError> {
  let fs = state.borrow::<FileSystemRc>().clone();
  let dir = match dir {
    Some(dir) => state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Borrowed(Path::new(dir)),
        OpenAccessKind::WriteNoFollow,
        Some(api_name),
      )?,
    None => {
      let dir = fs.tmp_dir().context("tmpdir")?;
      state
        .borrow_mut::<ende_permissions::PermissionsContainer>()
        .check_open_blind(
          Cow::Owned(dir),
          OpenAccessKind::WriteNoFollow,
          "TMP",
          Some(api_name),
        )?
    }
  };
  Ok((dir, fs))
}

fn make_temp_check_async<'a>(
  state: Rc<RefCell<OpState>>,
  dir: Option<&'a str>,
  api_name: &str,
) -> Result<(CheckedPath<'a>, FileSystemRc), FsOpsError> {
  let mut state = state.borrow_mut();
  let fs = state.borrow::<FileSystemRc>().clone();
  let dir = match dir {
    Some(dir) => state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Borrowed(Path::new(dir)),
        OpenAccessKind::WriteNoFollow,
        Some(api_name),
      )?,
    None => {
      let dir = fs.tmp_dir().context("tmpdir")?;
      state
        .borrow_mut::<ende_permissions::PermissionsContainer>()
        .check_open_blind(
          Cow::Owned(dir),
          OpenAccessKind::WriteNoFollow,
          "TMP",
          Some(api_name),
        )?
    }
  };
  Ok((dir, fs))
}

/// Identify illegal filename characters before attempting to use them in a filesystem
/// operation. We're a bit stricter with tempfile and tempdir names than with regular
/// files.
fn validate_temporary_filename_component(
  component: &str,
  _suffix: bool,
) -> Result<(), FsOpsError> {
  // Ban ASCII and Unicode control characters: these will often fail
  if let Some(c) = component.matches(|c: char| c.is_control()).next() {
    return Err(
      FsOpsErrorKind::InvalidControlCharacter(c.to_string()).into_box(),
    );
  }
  // Windows has the most restrictive filenames. As temp files aren't normal files, we just
  // use this set of banned characters for all platforms because wildcard-like files can also
  // be problematic in unix-like shells.

  // The list of banned characters in Windows:
  // https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file#naming-conventions

  // You might ask why <, >, and " are included in the Windows list? It's because they are
  // special wildcard implemented in the filesystem driver!
  // https://learn.microsoft.com/en-ca/archive/blogs/jeremykuhne/wildcards-in-windows
  if let Some(c) = component
    .matches(|c: char| "<>:\"/\\|?*".contains(c))
    .next()
  {
    return Err(FsOpsErrorKind::InvalidCharacter(c.to_string()).into_box());
  }

  // This check is only for Windows
  #[cfg(windows)]
  if _suffix && component.ends_with(|c: char| ". ".contains(c)) {
    return Err(FsOpsErrorKind::InvalidTrailingCharacter.into_box());
  }

  Ok(())
}

fn tmp_name(
  rng: &mut ThreadRng,
  dir: &Path,
  prefix: Option<&str>,
  suffix: Option<&str>,
) -> Result<PathBuf, FsOpsError> {
  let prefix = prefix.unwrap_or("");
  validate_temporary_filename_component(prefix, false)?;
  let suffix = suffix.unwrap_or("");
  validate_temporary_filename_component(suffix, true)?;

  // If we use a 32-bit number, we only need ~70k temp files before we have a 50%
  // chance of collision. By bumping this up to 64-bits, we require ~5 billion
  // before hitting a 50% chance.
  let unique = rng.r#gen::<u64>();
  let path = dir.join(format!("{prefix}{unique:08x}{suffix}"));

  Ok(path)
}

#[op2(stack_trace)]
#[allow(clippy::too_many_arguments, reason = "op")]
pub fn op_fs_write_file_sync(
  state: &mut OpState,
  #[string] path: &str,
  mode: Option<u32>,
  append: bool,
  create: bool,
  create_new: bool,
  data: Uint8Array,
  // (Ende only.) Called by `Ende.writeTextFileSync()`, for the prompt.
  text: bool,
) -> Result<(), FsOpsError> {
  let path = Path::new(path);

  let options = OpenOptions::write(create, append, create_new, mode);
  let fs = state.borrow::<FileSystemRc>().clone();
  let path = state
    .borrow::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(path),
      OpenAccessKind::Write,
      Some(if text {
        "Ende.writeTextFileSync()"
      } else {
        "Ende.writeFileSync()"
      }),
    )?;
  check_labelled_mode(&path, &options)?;

  // (Ende only.) See op_fs_open_sync.
  retry_moved_open(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    &options,
    OpenAccessKind::Write,
    if text {
      "Ende.writeTextFileSync()"
    } else {
      "Ende.writeFileSync()"
    },
    |path| fs.write_file_sync(path, options, &data),
  )?
  .context_path("writefile", &path)?;

  Ok(())
}

#[op2(stack_trace)]
#[allow(clippy::too_many_arguments, reason = "op")]
pub async fn op_fs_write_file_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  #[smi] mode: Option<u32>,
  append: bool,
  create: bool,
  create_new: bool,
  data: Uint8Array,
  #[smi] cancel_rid: Option<ResourceId>,
  // (Ende only.) Called by `Ende.writeTextFile()`, for the prompt.
  text: bool,
) -> Result<(), FsOpsError> {
  let path = PathBuf::from(path);

  let options = OpenOptions::write(create, append, create_new, mode);

  let (fs, cancel_handle, path) = {
    let state = state.borrow_mut();
    let cancel_handle = cancel_rid
      .and_then(|rid| state.resource_table.get::<CancelHandle>(rid).ok());
    let path = state
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(path),
        OpenAccessKind::Write,
        Some(if text {
          "Ende.writeTextFile()"
        } else {
          "Ende.writeFile()"
        }),
      )?;
    check_labelled_mode(&path, &options)?;
    (state.borrow::<FileSystemRc>().clone(), cancel_handle, path)
  };

  let fut = {
    let state = state.clone();
    // Shared, not copied, for a second attempt.
    let data = bytes::Bytes::from(data.0);
    async move {
      match fs
        .clone()
        .write_file_async(path.as_owned(), options, data.clone())
        .await
      {
        // (Ende only.) See op_fs_open_sync. Nothing was written: the open
        // found the move.
        Err(FsError::Moved(real)) => {
          let real = recheck_moved(
            state
              .borrow()
              .borrow::<ende_permissions::PermissionsContainer>(),
            real,
            &path,
            OpenAccessKind::Write,
            if text {
              "Ende.writeTextFile()"
            } else {
              "Ende.writeFile()"
            },
          )?;
          check_labelled_mode(&real, &options)?;
          fs.write_file_async(real, options, data).await
        }
        result => result,
      }
      .context_path("writefile", &path)
    }
  };

  if let Some(cancel_handle) = cancel_handle {
    let res = fut.or_cancel(cancel_handle).await;

    if let Some(cancel_rid) = cancel_rid
      && let Ok(res) = state.borrow_mut().resource_table.take_any(cancel_rid)
    {
      res.close();
    };

    res??;
  } else {
    fut.await?;
  }

  Ok(())
}

#[op2(stack_trace)]
pub fn op_fs_read_file_sync(
  state: &mut OpState,
  #[string] path: &str,
  #[smi] flags: Option<i32>,
) -> Result<Uint8Array, FsOpsError> {
  let path = Path::new(path);
  let options = if let Some(flags) = flags {
    OpenOptions::from(flags)
  } else {
    OpenOptions::read()
  };

  let fs = state.borrow::<FileSystemRc>().clone();
  let path = state
    .borrow::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(path),
      options.access_kind(),
      Some("Ende.readFileSync()"),
    )?;

  // (Ende only.) See op_fs_open_sync.
  let buf = retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    options.access_kind(),
    "Ende.readFileSync()",
    |path| fs.read_file_sync(path, options),
  )?
  .context_path("readfile", &path)?;

  // todo(https://github.com/denoland/deno/issues/27107): do not clone here
  Ok(buf.into_owned().to_vec().into())
}

#[op2(stack_trace)]
pub async fn op_fs_read_file_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  #[smi] cancel_rid: Option<ResourceId>,
  #[smi] flags: Option<i32>,
) -> Result<Uint8Array, FsOpsError> {
  let path = PathBuf::from(path);
  let options = if let Some(flags) = flags {
    OpenOptions::from(flags)
  } else {
    OpenOptions::read()
  };

  let (fs, cancel_handle, path) = {
    let state = state.borrow();
    let cancel_handle = cancel_rid
      .and_then(|rid| state.resource_table.get::<CancelHandle>(rid).ok());
    let path = state
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(path),
        options.access_kind(),
        Some("Ende.readFile()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), cancel_handle, path)
  };

  let fut = {
    let state = state.clone();
    async move {
      match fs.clone().read_file_async(path.as_owned(), options).await {
        // (Ende only.) See op_fs_open_sync.
        Err(FsError::Moved(real)) => {
          let real = recheck_moved(
            state
              .borrow()
              .borrow::<ende_permissions::PermissionsContainer>(),
            real,
            &path,
            options.access_kind(),
            "Ende.readFile()",
          )?;
          fs.read_file_async(real, options).await
        }
        result => result,
      }
      .context_path("readfile", &path)
    }
  };

  let buf = if let Some(cancel_handle) = cancel_handle {
    let res = fut.or_cancel(cancel_handle).await;

    if let Some(cancel_rid) = cancel_rid
      && let Ok(res) = state.borrow_mut().resource_table.take_any(cancel_rid)
    {
      res.close();
    };

    res??
  } else {
    fut.await?
  };

  // todo(https://github.com/denoland/deno/issues/27107): do not clone here
  Ok(buf.into_owned().to_vec().into())
}

#[op2(stack_trace)]
pub fn op_fs_read_file_text_sync(
  state: &mut OpState,
  #[string] path: &str,
) -> Result<FastString, FsOpsError> {
  let path = Path::new(path);

  let fs = state.borrow::<FileSystemRc>().clone();
  let path = state
    .borrow::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Borrowed(path),
      OpenAccessKind::Read,
      Some("Ende.readTextFileSync()"),
    )?;
  // (Ende only.) See op_fs_open_sync.
  let str = retry_moved(
    state.borrow::<ende_permissions::PermissionsContainer>(),
    &path,
    OpenAccessKind::Read,
    "Ende.readTextFileSync()",
    |path| fs.read_text_file_lossy_sync(path),
  )?
  .context_path("readfile", &path)?;
  Ok(match str {
    Cow::Borrowed(text) => FastString::from_static(text),
    Cow::Owned(value) => value.into(),
  })
}

#[op2(stack_trace)]
pub async fn op_fs_read_file_text_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  #[smi] cancel_rid: Option<ResourceId>,
) -> Result<FastString, FsOpsError> {
  let path = PathBuf::from(path);

  let (fs, cancel_handle, path) = {
    let state = state.borrow_mut();
    let cancel_handle = cancel_rid
      .and_then(|rid| state.resource_table.get::<CancelHandle>(rid).ok());
    let path = state
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Owned(path),
        OpenAccessKind::Read,
        Some("Ende.readTextFile()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), cancel_handle, path)
  };

  let fut = {
    let state = state.clone();
    async move {
      match fs.clone().read_text_file_lossy_async(path.as_owned()).await {
        // (Ende only.) See op_fs_open_sync.
        Err(FsError::Moved(real)) => {
          let real = recheck_moved(
            state
              .borrow()
              .borrow::<ende_permissions::PermissionsContainer>(),
            real,
            &path,
            OpenAccessKind::Read,
            "Ende.readTextFile()",
          )?;
          fs.read_text_file_lossy_async(real).await
        }
        result => result,
      }
      .context_path("readfile", &path)
    }
  };

  let str = if let Some(cancel_handle) = cancel_handle {
    let res = fut.or_cancel(cancel_handle).await;

    if let Some(cancel_rid) = cancel_rid
      && let Ok(res) = state.borrow_mut().resource_table.take_any(cancel_rid)
    {
      res.close();
    };

    res??
  } else {
    fut.await?
  };

  Ok(match str {
    Cow::Borrowed(text) => FastString::from_static(text),
    Cow::Owned(value) => value.into(),
  })
}

fn to_seek_from(offset: i64, whence: i32) -> Result<SeekFrom, FsOpsError> {
  let seek_from = match whence {
    0 => SeekFrom::Start(offset as u64),
    1 => SeekFrom::Current(offset),
    2 => SeekFrom::End(offset),
    _ => {
      return Err(FsOpsErrorKind::InvalidSeekMode(whence).into_box());
    }
  };
  Ok(seek_from)
}

#[op2(fast)]
#[number]
pub fn op_fs_seek_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  #[number] offset: i64,
  #[smi] whence: i32,
) -> Result<u64, FsOpsError> {
  let pos = to_seek_from(offset, whence)?;
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  let cursor = file.seek_sync(pos)?;
  Ok(cursor)
}

#[op2]
#[number]
pub async fn op_fs_seek_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  #[number] offset: i64,
  #[smi] whence: i32,
) -> Result<u64, FsOpsError> {
  let pos = to_seek_from(offset, whence)?;
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  let cursor = file.seek_async(pos).await?;
  Ok(cursor)
}

#[op2(fast)]
pub fn op_fs_file_sync_data_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  file.datasync_sync()?;
  Ok(())
}

#[op2]
pub async fn op_fs_file_sync_data_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  file.datasync_async().await?;
  Ok(())
}

#[op2(fast)]
pub fn op_fs_file_sync_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  file.sync_sync()?;
  Ok(())
}

#[op2]
pub async fn op_fs_file_sync_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  file.sync_async().await?;
  Ok(())
}

#[op2(fast)]
pub fn op_fs_file_stat_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  #[buffer] stat_out_buf: &mut [u32],
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  if let Some(path) = file.maybe_path() {
    _ = state
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Borrowed(path),
        OpenAccessKind::Read,
        Some("Ende.FsFile.prototype.statSync()"),
      )?;
  }
  let stat = file.stat_sync()?;
  let serializable_stat = SerializableStat::from(stat);
  serializable_stat.write(stat_out_buf);
  Ok(())
}

#[op2]
pub async fn op_fs_file_stat_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
) -> Result<SerializableStat, FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  if let Some(path) = file.maybe_path() {
    _ = state
      .borrow()
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Borrowed(path),
        OpenAccessKind::Read,
        Some("Ende.FsFile.prototype.stat()"),
      )?;
  }
  let stat = file.stat_async().await?;
  Ok(stat.into())
}

#[op2(fast)]
pub fn op_fs_flock_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  exclusive: bool,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  file.lock_sync(exclusive)?;
  Ok(())
}

#[op2]
pub async fn op_fs_flock_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  exclusive: bool,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  file.lock_async(exclusive).await?;
  Ok(())
}

#[op2(fast)]
pub fn op_fs_flock_try_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  exclusive: bool,
) -> Result<bool, FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  Ok(file.try_lock_sync(exclusive)?)
}

#[op2]
pub async fn op_fs_flock_try_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  exclusive: bool,
) -> Result<bool, FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  Ok(file.try_lock_async(exclusive).await?)
}

#[op2(fast)]
pub fn op_fs_funlock_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  file.unlock_sync()?;
  Ok(())
}

#[op2]
pub async fn op_fs_funlock_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  file.unlock_async().await?;
  Ok(())
}

#[op2(fast)]
pub fn op_fs_ftruncate_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  #[number] len: u64,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  file.truncate_sync(len)?;
  Ok(())
}

#[op2]
pub async fn op_fs_file_truncate_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  #[number] len: u64,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  file.truncate_async(len).await?;
  Ok(())
}

#[op2(fast)]
pub fn op_fs_futime_sync(
  state: &mut OpState,
  #[smi] rid: ResourceId,
  #[number] atime_secs: i64,
  #[smi] atime_nanos: u32,
  #[number] mtime_secs: i64,
  #[smi] mtime_nanos: u32,
) -> Result<(), FsOpsError> {
  let file =
    FileResource::get_file(state, rid).map_err(FsOpsErrorKind::Resource)?;
  if let Some(path) = file.maybe_path() {
    _ = state
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Borrowed(path),
        OpenAccessKind::WriteNoFollow,
        Some("Ende.FsFile.prototype.utimeSync()"),
      )?;
  }
  file.utime_sync(atime_secs, atime_nanos, mtime_secs, mtime_nanos)?;
  Ok(())
}

#[op2]
pub async fn op_fs_futime_async(
  state: Rc<RefCell<OpState>>,
  #[smi] rid: ResourceId,
  #[number] atime_secs: i64,
  #[smi] atime_nanos: u32,
  #[number] mtime_secs: i64,
  #[smi] mtime_nanos: u32,
) -> Result<(), FsOpsError> {
  let file = FileResource::get_file(&state.borrow(), rid)
    .map_err(FsOpsErrorKind::Resource)?;
  if let Some(path) = file.maybe_path() {
    _ = state
      .borrow()
      .borrow::<ende_permissions::PermissionsContainer>()
      .check_open(
        Cow::Borrowed(path),
        OpenAccessKind::WriteNoFollow,
        Some("Ende.FsFile.prototype.utime()"),
      )?;
  }
  file
    .utime_async(atime_secs, atime_nanos, mtime_secs, mtime_nanos)
    .await?;
  Ok(())
}

#[derive(Debug, deno_error::JsError)]
#[class(inherit)]
pub struct OperationError {
  operation: &'static str,
  kind: OperationErrorKind,
  #[inherit]
  pub err: FsError,
}

impl std::fmt::Display for OperationError {
  fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
    match &self.err {
      FsError::Io(e) => {
        std::fmt::Display::fmt(&e, f)?;
        f.write_str(": ")?;
      }
      FsError::Moved(_) | FsError::DestinationMoved(_) => {
        std::fmt::Display::fmt(&self.err, f)?;
        f.write_str(": ")?;
      }
      _ => {}
    }

    f.write_str(self.operation)?;

    match &self.kind {
      OperationErrorKind::Bare => Ok(()),
      OperationErrorKind::WithPath(path) => write!(f, " '{}'", path),
      OperationErrorKind::WithTwoPaths(from, to) => {
        write!(f, " '{}' -> '{}'", from, to)
      }
    }
  }
}

impl std::error::Error for OperationError {
  fn source(&self) -> Option<&(dyn Error + 'static)> {
    if let FsError::Io(err) = &self.err {
      Some(err)
    } else {
      None
    }
  }
}

#[derive(Debug)]
pub enum OperationErrorKind {
  Bare,
  WithPath(String),
  WithTwoPaths(String, String),
}

/// An error from an `Ende.Root` operation on `name`, a name under the root:
/// an escape keeps its own class (`PathEscape`), any other error reads like
/// the matching `Ende.*` function's.
pub(crate) fn root_operation_error(
  operation: &'static str,
  name: &Path,
  err: crate::FsRootError,
) -> FsOpsError {
  match err {
    crate::FsRootError::Io(err) => {
      FsOpsErrorKind::OperationError(OperationError {
        operation,
        kind: OperationErrorKind::WithPath(name.display().to_string()),
        err: FsError::Io(err),
      })
      .into_box()
    }
    escape => FsOpsErrorKind::Other(JsErrorBox::from_err(escape)).into_box(),
  }
}

trait MapErrContext {
  type R;

  fn context_fn<F>(self, f: F) -> Self::R
  where
    F: FnOnce(FsError) -> OperationError;

  fn context(self, desc: &'static str) -> Self::R;

  fn context_path<'a>(
    self,
    operation: &'static str,
    path: impl AsRef<PathWithRequested<'a>>,
  ) -> Self::R;

  fn context_two_path<'a>(
    self,
    operation: &'static str,
    from: impl AsRef<PathWithRequested<'a>>,
    to: impl AsRef<PathWithRequested<'a>>,
  ) -> Self::R;
}

impl<T> MapErrContext for Result<T, FsError> {
  type R = Result<T, FsOpsError>;

  fn context_fn<F>(self, f: F) -> Self::R
  where
    F: FnOnce(FsError) -> OperationError,
  {
    self.map_err(|err| FsOpsErrorKind::OperationError(f(err)).into_box())
  }

  fn context(self, operation: &'static str) -> Self::R {
    self.context_fn(move |err| OperationError {
      operation,
      kind: OperationErrorKind::Bare,
      err,
    })
  }

  fn context_path<'a>(
    self,
    operation: &'static str,
    path: impl AsRef<PathWithRequested<'a>>,
  ) -> Self::R {
    self.context_fn(|err| OperationError {
      operation,
      kind: OperationErrorKind::WithPath(path.as_ref().display().to_string()),
      err,
    })
  }

  fn context_two_path<'a>(
    self,
    operation: &'static str,
    oldpath: impl AsRef<PathWithRequested<'a>>,
    newpath: impl AsRef<PathWithRequested<'a>>,
  ) -> Self::R {
    self.context_fn(|err| OperationError {
      operation,
      kind: OperationErrorKind::WithTwoPaths(
        oldpath.as_ref().display().to_string(),
        newpath.as_ref().display().to_string(),
      ),
      err,
    })
  }
}

fn path_into_string(s: std::ffi::OsString) -> Result<String, FsOpsError> {
  s.into_string()
    .map_err(|e| FsOpsErrorKind::InvalidUtf8(e).into_box())
}

macro_rules! create_struct_writer {
  (pub struct $name:ident { $($field:ident: $type:ty),* $(,)? }) => {
    impl $name {
      fn write(self, buf: &mut [u32]) {
        let mut offset = 0;
        $(
          let value = self.$field as u64;
          buf[offset] = value as u32;
          buf[offset + 1] = (value >> 32) as u32;
          #[allow(unused_assignments, reason = "last assignment is unused")]
          {
            offset += 2;
          }
        )*
      }
    }

    #[derive(ToV8)]
    pub struct $name {
      $($field: $type),*
    }
  };
}

create_struct_writer! {
  pub struct SerializableStat {
    is_file: bool,
    is_directory: bool,
    is_symlink: bool,
    size: u64,
    // In milliseconds, like JavaScript. Available on both Unix or Windows.
    mtime_set: bool,
    mtime: i64,
    atime_set: bool,
    atime: i64,
    birthtime_set: bool,
    birthtime: i64,
    ctime_set: bool,
    ctime: i64,
    // Stats below are platform dependent.
    // On Unix, they are always available.
    // On Windows, the `*_set` fields are used
    // to indicate if the corresponding field is resolved.
    dev: u64,
    ino_set: bool,
    ino: u64,
    mode: u32,
    nlink_set: bool,
    nlink: u64,
    uid: u32,
    gid: u32,
    rdev: u64,
    blksize: u64,
    blocks_set: bool,
    blocks: u64,
    is_block_device: bool,
    is_char_device: bool,
    is_fifo: bool,
    is_socket: bool,
  }
}

impl From<FsStat> for SerializableStat {
  fn from(stat: FsStat) -> Self {
    SerializableStat {
      is_file: stat.is_file,
      is_directory: stat.is_directory,
      is_symlink: stat.is_symlink,
      size: stat.size,

      mtime_set: stat.mtime.is_some(),
      mtime: stat.mtime.unwrap_or(0),
      atime_set: stat.atime.is_some(),
      atime: stat.atime.unwrap_or(0),
      birthtime_set: stat.birthtime.is_some(),
      birthtime: stat.birthtime.unwrap_or(0),
      ctime_set: stat.ctime.is_some(),
      ctime: stat.ctime.unwrap_or(0),

      dev: stat.dev,
      ino_set: stat.ino.is_some(),
      ino: stat.ino.unwrap_or(0),
      mode: stat.mode,
      nlink_set: stat.nlink.is_some(),
      nlink: stat.nlink.unwrap_or(0),
      uid: stat.uid,
      gid: stat.gid,
      rdev: stat.rdev,
      blksize: stat.blksize,
      blocks_set: stat.blocks.is_some(),
      blocks: stat.blocks.unwrap_or(0),
      is_block_device: stat.is_block_device,
      is_char_device: stat.is_char_device,
      is_fifo: stat.is_fifo,
      is_socket: stat.is_socket,
    }
  }
}

#[cfg(all(test, any(unix, windows)))]
#[allow(
  clippy::disallowed_types,
  reason = "PermissionsContainer takes a std Arc"
)]
mod tests {
  use std::sync::Arc;

  #[cfg(unix)]
  use ende_permissions::LabelledWriteGuard;
  use ende_permissions::Permissions;
  use ende_permissions::PermissionsContainer;
  use ende_permissions::PermissionsOptions;
  use ende_permissions::RuntimePermissionDescriptorParser;
  use ende_permissions::ThreadLabel;

  use super::*;

  /// On a sandbox's thread, an executable created in its own folder is
  /// fine, but one a move sends elsewhere (a folder renamed between the
  /// check and the open) is refused before the second attempt, as it
  /// would have been if asked for there.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_moved_executable_create_is_checked_where_it_led() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let tmp = tempfile::TempDir::new().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir_all(real.join("own").join("x")).unwrap();
    std::fs::create_dir_all(real.join("data")).unwrap();
    let label = ThreadLabel::Sandbox("ops-moved-mode".to_string());
    ende_permissions::set_labelled_write_guard(LabelledWriteGuard {
      own_folders: vec![(label.clone(), vec![real.join("own")])],
      ..Default::default()
    });
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(vec![real.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let asked = real.join("own").join("x").join("run.sh");
    let moved = real.join("data").join("x").join("run.sh");
    let options = OpenOptions::write(true, false, false, Some(0o755));
    ende_permissions::set_thread_label(Some(label));
    let checked = permissions
      .check_open(Cow::Borrowed(&asked), OpenAccessKind::Write, None)
      .unwrap();
    // In its own folder, as asked for: allowed.
    check_labelled_mode(&checked, &options).unwrap();
    let mut attempts = 0;
    let result = retry_moved_open(
      &permissions,
      &checked,
      &options,
      OpenAccessKind::Write,
      "t",
      |_| {
        attempts += 1;
        if attempts == 1 {
          Err(FsError::Moved(moved.clone()))
        } else {
          Ok(())
        }
      },
    );
    ende_permissions::set_thread_label(None);
    ende_permissions::set_labelled_write_guard(LabelledWriteGuard::default());
    let err = result.expect_err("the moved create was attempted");
    assert!(err.to_string().contains("executable"), "{err}");
    assert_eq!(attempts, 1);
  }

  /// Held by every test that sets the labelled write guard, which the
  /// tests running alongside share, or makes labelled moves.
  use crate::verified::TEST_TURN as GUARD;

  /// Writes allowed under a fresh folder, denied in its `secret/inner`.
  #[cfg(unix)]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn deny_inner() -> (tempfile::TempDir, PathBuf, PermissionsContainer) {
    let tmp = tempfile::TempDir::new().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir_all(real.join("secret").join("inner")).unwrap();
    std::fs::create_dir_all(real.join("x")).unwrap();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let inner = real.join("secret").join("inner");
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![real.to_string_lossy().into_owned()]),
        allow_write: Some(vec![real.to_string_lossy().into_owned()]),
        deny_write: Some(vec![inner.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    (tmp, real, permissions)
  }

  /// An op on two paths: each path that led somewhere else is checked
  /// there once, the first by `Moved`, the second by `DestinationMoved`;
  /// a move into a denied folder is refused before the next attempt, and
  /// a second move of the same path is returned.
  #[cfg(unix)]
  #[test]
  fn each_moved_path_of_two_is_checked_where_it_led() {
    let (_tmp, real, permissions) = deny_inner();
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let check = |path: &Path| {
      permissions
        .check_open(Cow::Owned(path.to_path_buf()), leaf, None)
        .unwrap()
    };
    let (from, to) = (check(&real.join("x/a")), check(&real.join("x/b")));
    let moved = |name: &str| real.join("secret").join(name);
    let run = |answers: Vec<FsError>| {
      let mut answers = answers.into_iter();
      let mut tried = Vec::new();
      let result = retry_moved_pair(
        &permissions,
        (&from, Recheck::of(leaf)),
        (&to, Recheck::of(leaf)),
        "t",
        |_, _| Ok(()),
        |from, to| {
          tried.push((from.to_path_buf(), to.to_path_buf()));
          answers.next().map_or(Ok(()), Err)
        },
      );
      (result, tried)
    };

    let (result, tried) = run(vec![
      FsError::Moved(moved("a")),
      FsError::DestinationMoved(moved("b")),
    ]);
    result.unwrap().unwrap();
    assert_eq!(
      tried,
      vec![
        (from.to_path_buf(), to.to_path_buf()),
        (moved("a"), to.to_path_buf()),
        (moved("a"), moved("b")),
      ]
    );

    let (result, tried) =
      run(vec![FsError::DestinationMoved(moved("inner").join("b"))]);
    let err = result
      .map(|_| ())
      .expect_err("moved into the denied folder");
    assert!(err.to_string().contains("x/b"), "{err}");
    assert_eq!(tried.len(), 1);

    let (result, tried) =
      run(vec![FsError::Moved(moved("a")), FsError::Moved(moved("c"))]);
    let err = result.unwrap().unwrap_err();
    assert!(matches!(err, FsError::Moved(_)), "{err:?}");
    assert_eq!(tried.len(), 2);
  }

  /// A rename moves everything in its `oldpath`: where it led is checked
  /// strictly too, so a folder holding a denied path is refused there.
  #[cfg(unix)]
  #[test]
  fn a_moved_rename_is_checked_strictly_where_it_led() {
    let (_tmp, real, permissions) = deny_inner();
    let oldpath = permissions
      .check_open_strict(
        Cow::Owned(real.join("x").join("a")),
        READ_WRITE_LEAF_RESOLVED,
        None,
      )
      .unwrap();
    let secret = real.join("secret");
    RENAME_OLDPATH_RECHECK
      .run(&permissions, secret.clone(), &oldpath, "t")
      .expect_err("holds a denied path");
    Recheck::of(READ_WRITE_LEAF_RESOLVED)
      .run(&permissions, secret, &oldpath, "t")
      .unwrap();
  }

  /// A path that changed twice while being opened says so, the second path
  /// of an op on two as the first.
  #[cfg(unix)]
  #[test]
  fn a_second_move_is_named_in_the_error() {
    for err in [
      FsError::Moved(PathBuf::from("/x")),
      FsError::DestinationMoved(PathBuf::from("/x")),
    ] {
      let message = OperationError {
        operation: "rename",
        kind: OperationErrorKind::WithTwoPaths("a".into(), "b".into()),
        err,
      }
      .to_string();
      assert_eq!(
        message,
        "the path changed while it was being opened: rename 'a' -> 'b'"
      );
    }
  }

  /// On a sandbox's thread a copy keeps its source's mode, so the copy
  /// refuses an executable source outside the sandbox's own folder: the
  /// file it opens is judged, not what the path held when it was checked
  /// (here an executable renamed over the source in between). Nothing is
  /// created.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_copy_judges_the_mode_of_the_file_it_opened() {
    use std::os::unix::fs::PermissionsExt;

    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());

    let tmp = tempfile::TempDir::new().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    let own = real.join("own");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(real.join("out")).unwrap();
    std::fs::write(own.join("a.txt"), "text").unwrap();
    std::fs::write(own.join("x"), "#!/bin/sh").unwrap();
    std::fs::set_permissions(own.join("x"), PermissionsExt::from_mode(0o755))
      .unwrap();
    let label = ThreadLabel::Sandbox("ops-copy-mode".to_string());
    ende_permissions::set_labelled_write_guard(LabelledWriteGuard {
      own_folders: vec![(label.clone(), vec![own.clone()])],
      ..Default::default()
    });
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![real.to_string_lossy().into_owned()]),
        allow_write: Some(vec![real.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    ende_permissions::set_thread_label(Some(label));
    let check = |path: PathBuf, kind| {
      permissions
        .check_open(Cow::Owned(path), kind, None)
        .unwrap()
    };
    let from = check(own.join("a.txt"), OpenAccessKind::Read);
    let to = check(real.join("out").join("a"), WRITE_RESOLVED);
    let to_async = check(real.join("out").join("b"), WRITE_RESOLVED);
    std::fs::rename(own.join("x"), own.join("a.txt")).unwrap();
    let sync = RealFs.copy_file_sync(&from, &to);
    let r#async = tokio::runtime::Builder::new_current_thread()
      .enable_all()
      .build()
      .unwrap()
      .block_on(RealFs.copy_file_async(from.as_owned(), to_async.as_owned()));
    ende_permissions::set_thread_label(None);
    ende_permissions::set_labelled_write_guard(LabelledWriteGuard::default());
    for (result, name) in [(sync, "a"), (r#async, "b")] {
      let err = result.expect_err("the executable was copied");
      assert!(err.to_string().contains("executable"), "{err}");
      assert!(!real.join("out").join(name).exists());
    }
  }

  /// A rename asked for by the Data-volume form of a path (macOS) opens
  /// its folder at the firmlinked form: `Moved`, and that is checked
  /// strictly, so a folder holding a path denied in that form isn't moved,
  /// though the first check, of the form asked for, let it through.
  #[cfg(target_os = "macos")]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_moved_rename_on_disk_is_checked_strictly_where_it_led() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let tmp = tempfile::TempDir::new().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    let data = PathBuf::from("/System/Volumes/Data")
      .join(real.strip_prefix("/").unwrap());
    if !data.exists() {
      return;
    }
    std::fs::create_dir_all(real.join("x").join("d").join("inner")).unwrap();
    let grant = |path: &Path| path.to_string_lossy().into_owned();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![grant(&data), grant(&real)]),
        allow_write: Some(vec![grant(&data), grant(&real)]),
        deny_write: Some(vec![grant(&real.join("x").join("d").join("inner"))]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let oldpath = permissions
      .check_open_strict(
        Cow::Owned(data.join("x").join("d")),
        READ_WRITE_LEAF_RESOLVED,
        None,
      )
      .expect("the form asked for holds no denied path");
    let newpath = check_rename_newpath(
      &permissions,
      Cow::Owned(data.join("x").join("e")),
      "t",
    )
    .unwrap();
    let mut attempts = 0;
    let result = retry_moved_pair(
      &permissions,
      (&oldpath, RENAME_OLDPATH_RECHECK),
      (&newpath, rename_newpath_recheck()),
      "t",
      |_, _| Ok(()),
      |oldpath, newpath| {
        attempts += 1;
        RealFs.rename_sync(oldpath, newpath, &SourceLink::Any)
      },
    );
    let err = result.map(|_| ()).expect_err("renamed");
    assert!(err.to_string().contains("write access"), "{err}");
    assert_eq!(attempts, 1);
    assert!(real.join("x").join("d").join("inner").is_dir());
    assert!(!real.join("x").join("e").exists());
  }

  /// A sandbox's grant naming a link (`linked` -> `store`) follows that
  /// link as it is now. The sandbox may move links in its grants, so a
  /// link it moves or links is checked where it will lead from its new
  /// place: one to a file outside the grants can't be put at the grant's
  /// name, onto the grant's link or once that is removed; one into the
  /// grants moves as before.
  #[cfg(unix)]
  #[test]
  fn a_sandbox_cant_move_a_link_out_of_its_grants_onto_a_grant() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    for label in [
      ThreadLabel::Sandbox("ops-moved-link".to_string()),
      ThreadLabel::Extension("@ops/moved-link".to_string()),
    ] {
      cant_move_a_link_out_of_the_grants_onto_a_grant(label);
    }
  }

  /// [`a_sandbox_cant_move_a_link_out_of_its_grants_onto_a_grant`] on the
  /// thread of `label`, an extension's or a sandbox's.
  #[cfg(unix)]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn cant_move_a_link_out_of_the_grants_onto_a_grant(label: ThreadLabel) {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let tmp = tempfile::TempDir::new().unwrap();
    let real = std::fs::canonicalize(tmp.path()).unwrap();
    for folder in ["store", "out", "out/sub", "elsewhere"] {
      std::fs::create_dir(real.join(folder)).unwrap();
    }
    let target = real.join("elsewhere").join("target.txt");
    std::fs::write(&target, "outside").unwrap();
    std::fs::write(real.join("out").join("data"), "in").unwrap();
    let link = |to: &Path, at: &[&str]| {
      let at = at.iter().fold(real.clone(), |path, part| path.join(part));
      std::os::unix::fs::symlink(to, at).unwrap();
    };
    link(Path::new("store"), &["linked"]);
    link(&target, &["out", "l"]);
    link(&target, &["out", "l2"]);
    link(Path::new("data"), &["out", "in"]);
    // Relative: `out/data` from `out/sub`, inside the grants; from
    // `linked`'s folder it leads out of them.
    link(Path::new("../data"), &["out", "sub", "rel"]);
    let grant = |name: &str| real.join(name).to_string_lossy().into_owned();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![grant("out"), grant("linked")]),
        allow_write: Some(vec![grant("out"), grant("linked")]),
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), perms);
    let rename = |from: &str, to: &str| -> Result<(), String> {
      let check = |name: &str, kind| {
        permissions
          .check_open_strict(Cow::Owned(real.join(name)), kind, None)
          .map_err(|err| err.to_string())
      };
      let from = check(from, READ_WRITE_LEAF_RESOLVED)?;
      let to = check(to, WRITE_LEAF_RESOLVED)?;
      let result = retry_moved_pair(
        &permissions,
        (&from, RENAME_OLDPATH_RECHECK),
        (&to, rename_newpath_recheck()),
        "t",
        |_, _| Ok(()),
        |from, to| {
          let source = rename_source(&permissions, from, to, "t")?;
          RealFs.rename_sync(from, to, &source)
        },
      )
      .map_err(|err| err.to_string())?;
      raise_denial(result)
        .map_err(|err| err.to_string())?
        .map_err(|err| err.to_string())
    };
    ende_permissions::set_thread_label(Some(label));
    let results = [
      rename("out/in", "out/in2"),
      rename("out/l", "linked"),
      rename("out/sub/rel", "linked"),
    ];
    std::fs::remove_file(real.join("linked")).unwrap();
    let after_removal = rename("out/l2", "linked");
    ende_permissions::set_thread_label(None);
    let [moved_in, onto, relative] = results;
    moved_in.unwrap();
    for err in [onto, relative, after_removal] {
      let err = err.expect_err("moved onto the grant's name");
      assert!(err.contains("Requires read access"), "{err}");
    }
    assert!(std::fs::symlink_metadata(real.join("out").join("l2")).is_ok());
    assert!(std::fs::symlink_metadata(real.join("linked")).is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "outside");
  }

  /// A temp folder (resolved; on Windows without `\\?\`) holding
  /// `folders`, and permissions granting read and write to each of
  /// `grants` in it.
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn labelled_fixture(
    folders: &[&str],
    grants: &[&str],
  ) -> (tempfile::TempDir, PathBuf, PermissionsContainer) {
    let tmp = tempfile::TempDir::new().unwrap();
    let real = deno_path_util::strip_unc_prefix(
      std::fs::canonicalize(tmp.path()).unwrap(),
    );
    for folder in folders {
      std::fs::create_dir_all(real.join(folder)).unwrap();
    }
    let grants = grants
      .iter()
      .map(|name| real.join(name).to_string_lossy().into_owned())
      .collect::<Vec<_>>();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(grants.clone()),
        allow_write: Some(grants),
        ..Default::default()
      },
    )
    .unwrap();
    (
      tmp,
      real,
      PermissionsContainer::new(Arc::new(parser), perms),
    )
  }

  /// Renames `from` to `to` (in `real`) as `Ende.renameSync()` does, on
  /// the current thread; `between` runs between its first look at the
  /// source and its first act.
  fn rename_between(
    permissions: &PermissionsContainer,
    real: &Path,
    (from, to): (&str, &str),
    between: impl FnOnce(),
  ) -> Result<(), String> {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let check = |name: &str, kind| {
      permissions
        .check_open_strict(Cow::Owned(real.join(name)), kind, None)
        .map_err(|err| err.to_string())
    };
    let from = check(from, READ_WRITE_LEAF_RESOLVED)?;
    let to = check(to, WRITE_LEAF_RESOLVED)?;
    let mut between = Some(between);
    let result = retry_moved_pair(
      permissions,
      (&from, RENAME_OLDPATH_RECHECK),
      (&to, rename_newpath_recheck()),
      "t",
      |_, _| Ok(()),
      |from, to| {
        let source = rename_source(permissions, from, to, "t")?;
        if let Some(between) = between.take() {
          between();
        }
        RealFs.rename_sync(from, to, &source)
      },
    )
    .map_err(|err| err.to_string())?;
    raise_denial(result)
      .map_err(|err| err.to_string())?
      .map_err(|err| err.to_string())
  }

  /// A sandbox can't move or hard-link a link to a folder, even one inside
  /// its grants: what the folder holds isn't checked, and a grant's path
  /// may go on from it with `..`. A link to a file there moves.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_sandbox_cant_move_or_link_a_link_to_a_folder() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) = labelled_fixture(&["out/dir"], &["out"]);
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    std::os::unix::fs::symlink("dir", out.join("dl")).unwrap();
    std::os::unix::fs::symlink("f", out.join("fl")).unwrap();
    let label = ThreadLabel::Sandbox("ops-folder-link".to_string());
    ende_permissions::set_thread_label(Some(label));
    let renamed =
      rename_between(&permissions, &real, ("out/dl", "out/dl2"), || {});
    let linked = (|| {
      let check = |name: &str, kind| {
        permissions
          .check_open(Cow::Owned(real.join(name)), kind, None)
          .unwrap()
      };
      let from = check("out/dl", READ_WRITE_LEAF_RESOLVED);
      let to = check("out/dl3", WRITE_LEAF_RESOLVED);
      let source = source_link(&permissions, &from, &to, "t")?;
      RealFs.link_sync(&from, &to, &source)
    })();
    let file_link =
      rename_between(&permissions, &real, ("out/fl", "out/fl2"), || {});
    ende_permissions::set_thread_label(None);
    let err = renamed.expect_err("moved a link to a folder");
    assert!(err.contains("a link to a folder (\"dir\")"), "{err}");
    let err = linked.expect_err("linked a link to a folder").to_string();
    assert!(err.contains("a link to a folder (\"dir\")"), "{err}");
    file_link.unwrap();
    assert!(std::fs::symlink_metadata(out.join("dl")).is_ok());
    assert!(std::fs::symlink_metadata(out.join("dl2")).is_err());
    assert!(std::fs::symlink_metadata(out.join("dl3")).is_err());
  }

  /// A folder a sandbox moves carries its links along: each is checked
  /// where it will lead from its new place, a relative one climbing from
  /// its own depth in the folder. `box/a/l` -> `../../../f` leads to
  /// `out/f` from `out/x/box` and from `out/y/box`, but out of the grants
  /// from `out/box`; `box/a/in` -> `../b/g` stays in the folder.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_moved_folders_links_are_checked_from_their_new_depth() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) =
      labelled_fixture(&["out/x/box/a", "out/x/box/b", "out/y"], &["out"]);
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    std::fs::write(real.join("f"), "outside").unwrap();
    std::fs::write(out.join("x/box/b/g"), "in").unwrap();
    std::os::unix::fs::symlink("../../../f", out.join("x/box/a/l")).unwrap();
    std::os::unix::fs::symlink("../b/g", out.join("x/box/a/in")).unwrap();
    let label = ThreadLabel::Sandbox("ops-folder-depth".to_string());
    ende_permissions::set_thread_label(Some(label));
    let same_depth =
      rename_between(&permissions, &real, ("out/x/box", "out/y/box"), || {});
    let shallower =
      rename_between(&permissions, &real, ("out/y/box", "out/box"), || {});
    ende_permissions::set_thread_label(None);
    same_depth.unwrap();
    let err = shallower.expect_err("moved a link out of the grants");
    assert!(err.contains("box/a/l\", a link to \"../../../f\""), "{err}");
    assert!(out.join("y/box/a/l").exists());
    assert!(!out.join("box").exists());
  }

  /// A labelled move that can carry a link (here one into the folder being
  /// moved) landing between a folder rename's walk and its act makes the
  /// rename look again (`Moved`), and the link it carries in is checked:
  /// fine from `out/x/box`, out of the grants from `out/box`.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_link_moved_in_after_a_folder_walk_is_checked() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) = labelled_fixture(&["out/x/box"], &["out"]);
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    std::fs::write(real.join("f"), "outside").unwrap();
    std::os::unix::fs::symlink("../../f", out.join("l")).unwrap();
    let label = ThreadLabel::Sandbox("ops-folder-race".to_string());
    ende_permissions::set_thread_label(Some(label));
    let mut moved_in = None;
    let result =
      rename_between(&permissions, &real, ("out/x/box", "out/box"), || {
        let check = |name: &str, kind| {
          permissions
            .check_open_strict(Cow::Owned(real.join(name)), kind, None)
            .unwrap()
        };
        let from = check("out/l", READ_WRITE_LEAF_RESOLVED);
        let to = check("out/x/box/l", WRITE_LEAF_RESOLVED);
        let source = rename_source(&permissions, &from, &to, "t");
        moved_in = Some(
          source.and_then(|source| RealFs.rename_sync(&from, &to, &source)),
        );
      });
    ende_permissions::set_thread_label(None);
    moved_in.unwrap().unwrap();
    let err = result.expect_err("moved the folder unchecked");
    assert!(err.contains("box/l\", a link to \"../../f\""), "{err}");
    assert!(std::fs::symlink_metadata(out.join("x/box/l")).is_ok());
    assert!(!out.join("box").exists());
  }

  /// A link in a folder a sandbox moves that leads to a file from where it
  /// is, but to a folder from its new place, is refused as a moved link to
  /// a folder is: `b2/dl` -> `../../../out` is the file `out/out` from
  /// `out/s/t/b2`, and the folder `out` from `out/a/b`.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_moved_folders_link_leading_to_a_folder_from_there_is_refused() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) =
      labelled_fixture(&["out/s/t/b2", "out/a"], &["out"]);
    let out = real.join("out");
    std::fs::write(out.join("out"), "a file").unwrap();
    std::os::unix::fs::symlink("../../../out", out.join("s/t/b2/dl")).unwrap();
    let label = ThreadLabel::Sandbox("ops-folder-link-later".to_string());
    ende_permissions::set_thread_label(Some(label));
    let result =
      rename_between(&permissions, &real, ("out/s/t/b2", "out/a/b"), || {});
    ende_permissions::set_thread_label(None);
    let err = result.expect_err("moved a link that leads to a folder there");
    assert!(
      err.contains("b2/dl\", a link to \"../../../out\", which from there would lead to a folder"),
      "{err}"
    );
    assert!(!out.join("a/b").exists());
  }

  /// A sandbox's grant that follows a symlink whose target climbs with
  /// `..`, itself or further along its chain, gives it nothing, and the
  /// denial says why; one without `..` works. The app's own thread isn't
  /// held to this.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_grant_following_a_link_that_climbs_gives_a_sandbox_nothing() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) =
      labelled_fixture(&["out/a"], &["out", "linked", "chained", "plain"]);
    std::fs::write(real.join("out/f"), "in").unwrap();
    let link = |to: &Path, at: &str| {
      std::os::unix::fs::symlink(to, real.join(at)).unwrap();
    };
    link(&real.join("out/a/../f"), "linked");
    link(Path::new("mid"), "chained");
    link(Path::new("out/a/../f"), "mid");
    link(&real.join("out/f"), "plain");
    let write = |name: &str| {
      permissions
        .check_open(Cow::Owned(real.join(name)), OpenAccessKind::Write, None)
        .map(drop)
        .map_err(|err| err.to_string())
    };
    let label = ThreadLabel::Sandbox("ops-climbing-grant".to_string());
    ende_permissions::set_thread_label(Some(label));
    let results = [write("linked"), write("chained"), write("plain")];
    ende_permissions::set_thread_label(None);
    let [linked, chained, plain] = results;
    let err = linked.expect_err("followed a link that climbs");
    assert!(err.contains("linked\", a symlink whose target"), "{err}");
    assert!(err.contains("climbs with \"..\""), "{err}");
    let err = chained.expect_err("followed a chain through a link that climbs");
    assert!(err.contains("mid\", a symlink whose target"), "{err}");
    plain.unwrap();
    write("linked").unwrap();
  }

  /// A link target says where it leads when it is relative to the link's
  /// folder or absolute; on Windows only on a drive (`C:\`, `\\?\C:\`): a
  /// root without a drive (`\x`, or a system path read as stored), a drive
  /// without a root (`C:x`), a share or a device doesn't.
  #[test]
  fn a_link_target_says_where_it_leads_when_relative_or_absolute() {
    for placed in ["x", "../x", "./x", "a/b"] {
      assert!(target_is_placed(Path::new(placed)), "{placed}");
    }
    #[cfg(unix)]
    assert!(target_is_placed(Path::new("/x")));
    #[cfg(windows)]
    {
      for placed in [r"C:\x", r"\\?\C:\x", r"..\x"] {
        assert!(target_is_placed(Path::new(placed)), "{placed}");
      }
      for unplaced in [
        r"\x",
        r"\Device\HarddiskVolume1\x",
        r"C:x",
        "C:",
        r"\\server\share\x",
        r"\\?\UNC\server\share\x",
        r"\??\UNC\server\share\x",
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\x",
        r"\\?\PIPE\x",
        r"\??\PIPE\x",
        r"\\.\pipe\x",
        r"\\.\C:\x",
        r"\\?\Volume{00000000-0000-0000-0000-000000000000}\x",
        // Never read so (std and `reparse_target` give `C:\`); placed
        // raw it would land under `to`'s drive root.
        r"\??\C:\x",
      ] {
        assert!(!target_is_placed(Path::new(unplaced)), "{unplaced}");
      }
    }
  }

  /// Windows: makes `link` (a new folder with `folder`, else a new file) a
  /// symlink whose reparse data holds `target` exactly as given, with
  /// `relative` as its relative flag: what `CreateSymbolicLinkW` would
  /// rewrite (a system path without `\??\`, a drive without a root).
  /// `false` where this process may not (it needs the symlink right, as
  /// an administrator has, which it enables; asserted on CI, with the OS
  /// error).
  #[cfg(windows)]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn raw_symlink(
    link: &Path,
    target: &str,
    relative: bool,
    folder: bool,
  ) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    use windows_sys::Win32::System::IO::DeviceIoControl;

    // From winioctl.h and winnt.h.
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    if folder {
      std::fs::create_dir(link).unwrap();
    } else {
      std::fs::write(link, "").unwrap();
    }
    let name = target
      .encode_utf16()
      .flat_map(u16::to_le_bytes)
      .collect::<Vec<u8>>();
    let len = name.len() as u16;
    // REPARSE_DATA_BUFFER for a symlink: tag, length of what follows the
    // header, reserved; the substitute and print names' offsets and lengths
    // (the same name twice), the flags, then the names.
    let mut data = Vec::new();
    data.extend(IO_REPARSE_TAG_SYMLINK.to_le_bytes());
    data.extend((12 + 2 * len).to_le_bytes());
    data.extend(0u16.to_le_bytes());
    for field in [0, len, len, len] {
      data.extend(field.to_le_bytes());
    }
    data.extend(u32::from(relative).to_le_bytes());
    data.extend(&name);
    data.extend(&name);
    let file = std::fs::OpenOptions::new()
      .write(true)
      .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
      .open(link)
      .unwrap();
    let set = || {
      enable_symlink_privilege()?;
      let mut returned = 0u32;
      // SAFETY: `file` is open, and `data` readable for its length, for
      // the duration of the call, which is synchronous and returns
      // nothing.
      let ok = unsafe {
        DeviceIoControl(
          file.as_raw_handle() as _,
          FSCTL_SET_REPARSE_POINT,
          data.as_ptr().cast(),
          data.len() as u32,
          std::ptr::null_mut(),
          0,
          &mut returned,
          std::ptr::null_mut(),
        )
      };
      if ok == 0 {
        return Err(std::io::Error::last_os_error());
      }
      Ok(())
    };
    let result = set();
    assert!(
      result.is_ok() || std::env::var_os("CI").is_none(),
      "this CI runner may not make symlinks: {result:?}"
    );
    if let Err(err) = &result {
      #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
      {
        eprintln!("skipping the raw symlink cases: {err}");
      }
    }
    result.is_ok()
  }

  /// Windows: enables the right to make symlinks in this process's token.
  /// An administrator holds it disabled: `CreateSymbolicLinkW` enables it
  /// itself, but setting a symlink's reparse data directly needs it
  /// enabled (else `ERROR_PRIVILEGE_NOT_HELD`).
  #[cfg(windows)]
  fn enable_symlink_privilege() -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Foundation::ERROR_NOT_ALL_ASSIGNED;
    use windows_sys::Win32::Foundation::LUID;
    use windows_sys::Win32::Security::AdjustTokenPrivileges;
    use windows_sys::Win32::Security::LUID_AND_ATTRIBUTES;
    use windows_sys::Win32::Security::LookupPrivilegeValueW;
    use windows_sys::Win32::Security::SE_PRIVILEGE_ENABLED;
    use windows_sys::Win32::Security::TOKEN_ADJUST_PRIVILEGES;
    use windows_sys::Win32::Security::TOKEN_PRIVILEGES;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    use windows_sys::Win32::System::Threading::OpenProcessToken;

    let name = "SeCreateSymbolicLinkPrivilege"
      .encode_utf16()
      .chain([0])
      .collect::<Vec<u16>>();
    let mut luid = LUID {
      LowPart: 0,
      HighPart: 0,
    };
    // SAFETY: `name` is NUL-terminated and `luid` writable for the call.
    if unsafe {
      LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid)
    } == 0
    {
      return Err(std::io::Error::last_os_error());
    }
    let mut token = std::ptr::null_mut();
    // SAFETY: the current process's pseudo handle needs no closing, and
    // `token` is writable for the call.
    if unsafe {
      OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token)
    } == 0
    {
      return Err(std::io::Error::last_os_error());
    }
    let privileges = TOKEN_PRIVILEGES {
      PrivilegeCount: 1,
      Privileges: [LUID_AND_ATTRIBUTES {
        Luid: luid,
        Attributes: SE_PRIVILEGE_ENABLED,
      }],
    };
    // SAFETY: `token` is open and `privileges` readable for the call; no
    // previous state is asked for.
    let ok = unsafe {
      AdjustTokenPrivileges(
        token,
        0,
        &privileges,
        0,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
      )
    };
    // Read before CloseHandle: it succeeds with ERROR_NOT_ALL_ASSIGNED
    // where the token doesn't hold the right at all.
    let err = std::io::Error::last_os_error();
    // SAFETY: `token` is open and owned here.
    unsafe { CloseHandle(token) };
    if ok == 0 || err.raw_os_error() == Some(ERROR_NOT_ALL_ASSIGNED as i32) {
      return Err(err);
    }
    Ok(())
  }

  /// Windows: a sandbox's grant naming a link whose target the walk can't
  /// follow (a system path read as stored, `\GLOBAL??\C:\...`, which
  /// Windows follows) gives nothing: what the walk couldn't follow is
  /// never resolved again to meet the grant's resolution.
  #[cfg(windows)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn windows_a_grant_through_a_link_the_walk_cant_follow_gives_nothing() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) = labelled_fixture(&["out"], &["nt"]);
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    let target = format!(r"\GLOBAL??\{}", out.display());
    if !raw_symlink(&real.join("nt"), &target, false, true) {
      return;
    }
    // Windows follows it; std reads it as stored.
    assert_eq!(
      std::fs::canonicalize(real.join("nt")).unwrap(),
      std::fs::canonicalize(&out).unwrap()
    );
    assert_eq!(
      std::fs::read_link(real.join("nt")).unwrap(),
      Path::new(&target)
    );
    let label = ThreadLabel::Sandbox("ops-windows-unfollowed".to_string());
    ende_permissions::set_thread_label(Some(label));
    let result = permissions.check_open(
      Cow::Owned(real.join("nt").join("f")),
      OpenAccessKind::Write,
      None,
    );
    ende_permissions::set_thread_label(None);
    assert!(result.is_err(), "the grant held through a link not walked");
  }

  /// Windows: a sandbox can't move or carry a link whose target doesn't
  /// say where it leads (see `target_is_placed`): a system path read as
  /// stored, a root without a drive, a drive without a root.
  #[cfg(windows)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn windows_a_sandbox_cant_move_a_link_whose_target_says_no_place() {
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) = labelled_fixture(&["out/box"], &["out"]);
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    let drive = out.components().next().unwrap().as_os_str().to_owned();
    let links = [
      (
        "nt",
        format!(r"\GLOBAL??\{}", out.join("f").display()),
        false,
      ),
      ("rooted", r"\f".to_string(), true),
      ("drive", format!("{}f", drive.to_string_lossy()), true),
    ];
    for (name, target, relative) in &links {
      if !raw_symlink(&out.join(name), target, *relative, false) {
        return;
      }
    }
    let held = format!(r"\GLOBAL??\{}", out.join("f").display());
    assert!(raw_symlink(
      &out.join("box").join("nt"),
      &held,
      false,
      false
    ));
    let label = ThreadLabel::Sandbox("ops-windows-unplaced".to_string());
    ende_permissions::set_thread_label(Some(label));
    let moved = links
      .iter()
      .map(|(name, ..)| {
        let (from, to) = (format!("out/{name}"), format!("out/{name}2"));
        rename_between(&permissions, &real, (from.as_str(), to.as_str()), || {})
      })
      .collect::<Vec<_>>();
    let carried =
      rename_between(&permissions, &real, ("out/box", "out/box2"), || {});
    ende_permissions::set_thread_label(None);
    for ((name, ..), result) in links.iter().zip(moved) {
      let err = result.expect_err("moved a link that says no place");
      assert!(err.contains("doesn't say where it leads"), "{name}: {err}");
      assert!(std::fs::symlink_metadata(out.join(name)).is_ok());
    }
    let err = carried.expect_err("moved a folder holding such a link");
    assert!(err.contains("where Ende can't tell"), "{err}");
    assert!(out.join("box").is_dir());
  }

  /// Windows: whether this process may make symlinks (an administrator, or
  /// developer mode); junctions need no right. On CI (`CI` set) it must.
  #[cfg(windows)]
  fn may_symlink() -> bool {
    let tmp = tempfile::TempDir::new().unwrap();
    let made =
      std::os::windows::fs::symlink_file("t", tmp.path().join("l")).is_ok();
    // A CI runner that can't would drop these cases unseen.
    assert!(
      made || std::env::var_os("CI").is_none(),
      "this CI runner may not make symlinks"
    );
    if !made {
      #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
      {
        eprintln!("skipping the symlink cases: this process may not make them");
      }
    }
    made
  }

  /// Windows: a junction is a link to a folder, so a sandbox can't move or
  /// hard-link one, even one inside its grants, as
  /// `a_sandbox_cant_move_or_link_a_link_to_a_folder` checks on Unix; nor a
  /// directory symlink, where this process may make one. A file moves.
  #[cfg(windows)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn windows_a_sandbox_cant_move_or_link_a_junction() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) = labelled_fixture(&["out/dir"], &["out"]);
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    junction::create(out.join("dir"), out.join("jl")).unwrap();
    let mut links = vec!["jl"];
    if std::os::windows::fs::symlink_dir("dir", out.join("sl")).is_ok() {
      links.push("sl");
    }
    let label = ThreadLabel::Sandbox("ops-windows-junction".to_string());
    ende_permissions::set_thread_label(Some(label));
    let results = links
      .iter()
      .map(|link| {
        let (from, to) = (format!("out/{link}"), format!("out/{link}2"));
        let renamed = rename_between(
          &permissions,
          &real,
          (from.as_str(), to.as_str()),
          || {},
        );
        let check = |name: String, kind| {
          permissions
            .check_open(Cow::Owned(real.join(name)), kind, None)
            .unwrap()
        };
        let from = check(from, READ_WRITE_LEAF_RESOLVED);
        let to = check(format!("out/{link}3"), WRITE_LEAF_RESOLVED);
        let linked = source_link(&permissions, &from, &to, "t")
          .and_then(|source| RealFs.link_sync(&from, &to, &source))
          .map_err(|err| err.to_string());
        (renamed, linked)
      })
      .collect::<Vec<_>>();
    let file = rename_between(&permissions, &real, ("out/f", "out/f2"), || {});
    ende_permissions::set_thread_label(None);
    for (link, (renamed, linked)) in links.iter().zip(results) {
      let err = renamed.expect_err("moved a link to a folder");
      assert!(err.contains("a link to a folder"), "{link}: {err}");
      let err = linked.expect_err("linked a link to a folder");
      assert!(err.contains("a link to a folder"), "{link}: {err}");
      assert!(std::fs::symlink_metadata(out.join(link)).is_ok());
      for moved in [format!("{link}2"), format!("{link}3")] {
        assert!(std::fs::symlink_metadata(out.join(moved)).is_err());
      }
    }
    file.unwrap();
  }

  /// Windows: as `a_sandbox_cant_move_a_link_out_of_its_grants_onto_a_grant`
  /// on Unix: a symlink a sandbox moves is checked where it will lead from
  /// its new place, here onto a grant that is a junction (`linked` ->
  /// `store`). Needs a process that may make symlinks.
  #[cfg(windows)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn windows_a_sandbox_cant_move_a_link_out_of_its_grants() {
    if !may_symlink() {
      return;
    }
    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) =
      labelled_fixture(&["store", "out/sub", "elsewhere"], &["out", "linked"]);
    let out = real.join("out");
    let target = real.join("elsewhere").join("target.txt");
    std::fs::write(&target, "outside").unwrap();
    std::fs::write(out.join("data"), "in").unwrap();
    junction::create(real.join("store"), real.join("linked")).unwrap();
    let link = |to: &Path, at: &str| {
      std::os::windows::fs::symlink_file(to, out.join(at)).unwrap();
    };
    link(&target, "l");
    link(Path::new("data"), "in");
    // Relative: `out\data` from `out\sub`, inside the grants; from
    // `linked`'s folder (`store`) it leads out of them.
    link(Path::new(r"..\data"), r"sub\rel");
    let label = ThreadLabel::Sandbox("ops-windows-moved-link".to_string());
    ende_permissions::set_thread_label(Some(label));
    let rename = |from: &str, to: &str| {
      rename_between(&permissions, &real, (from, to), || {})
    };
    let results = [
      rename("out/in", "out/in2"),
      rename("out/l", "out/l2"),
      rename("out/sub/rel", "linked/rel"),
    ];
    ende_permissions::set_thread_label(None);
    let [moved_in, out_of_the_grants, relative] = results;
    moved_in.unwrap();
    for err in [out_of_the_grants, relative] {
      let err = err.expect_err("moved a link out of the grants");
      assert!(err.contains("Requires read access"), "{err}");
    }
    assert!(std::fs::symlink_metadata(out.join("l")).is_ok());
    assert!(std::fs::symlink_metadata(out.join("sub").join("rel")).is_ok());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "outside");
  }

  /// Windows: as `a_moved_folders_links_are_checked_from_their_new_depth`
  /// and `a_link_moved_in_after_a_folder_walk_is_checked` on Unix: a folder
  /// a sandbox moves carries its symlinks along, each checked where it
  /// will lead from its new place, one moved in after the walk too. A
  /// folder holding a junction can't be moved (a link to a folder). The
  /// symlink cases need a process that may make symlinks.
  #[cfg(windows)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn windows_a_moved_folder_carries_its_links() {
    use crate::FileSystem;
    use crate::std_fs::RealFs;

    let _guard = GUARD.lock().unwrap_or_else(|err| err.into_inner());
    let (_tmp, real, permissions) = labelled_fixture(
      &["out/x/box/a", "out/y", "out/z/jbox", "out/r/box"],
      &["out"],
    );
    let out = real.join("out");
    std::fs::write(out.join("f"), "in").unwrap();
    std::fs::write(real.join("f"), "outside").unwrap();
    junction::create(out.join("y"), out.join("z/jbox/j")).unwrap();
    let symlinks = may_symlink();
    if symlinks {
      let link = |to: &str, at: &str| {
        std::os::windows::fs::symlink_file(to, out.join(at)).unwrap();
      };
      link(r"..\..\..\f", "x/box/a/l");
      link(r"..\..\f", "l");
    }
    let label = ThreadLabel::Sandbox("ops-windows-folder".to_string());
    ende_permissions::set_thread_label(Some(label));
    let junction =
      rename_between(&permissions, &real, ("out/z/jbox", "out/jbox"), || {});
    let moves = symlinks.then(|| {
      let same_depth =
        rename_between(&permissions, &real, ("out/x/box", "out/y/box"), || {});
      let shallower =
        rename_between(&permissions, &real, ("out/y/box", "out/box"), || {});
      let mut moved_in = None;
      let raced =
        rename_between(&permissions, &real, ("out/r/box", "out/box"), || {
          let check = |name: &str, kind| {
            permissions
              .check_open_strict(Cow::Owned(real.join(name)), kind, None)
              .unwrap()
          };
          let from = check("out/l", READ_WRITE_LEAF_RESOLVED);
          let to = check("out/r/box/l", WRITE_LEAF_RESOLVED);
          let source = rename_source(&permissions, &from, &to, "t");
          moved_in = Some(
            source.and_then(|source| RealFs.rename_sync(&from, &to, &source)),
          );
        });
      (same_depth, shallower, moved_in, raced)
    });
    ende_permissions::set_thread_label(None);
    let err = junction.expect_err("moved a folder holding a junction");
    assert!(err.contains("jbox"), "{err}");
    assert!(std::fs::symlink_metadata(out.join("z/jbox/j")).is_ok());
    let Some((same_depth, shallower, moved_in, raced)) = moves else {
      return;
    };
    same_depth.unwrap();
    let err = shallower.expect_err("moved a link out of the grants");
    assert!(err.contains(r#"a link to "..\..\..\f""#), "{err}");
    assert!(out.join("y/box/a/l").exists());
    moved_in.unwrap().unwrap();
    let err = raced.expect_err("moved the folder unchecked");
    assert!(err.contains(r#"a link to "..\..\f""#), "{err}");
    assert!(std::fs::symlink_metadata(out.join("r/box/l")).is_ok());
    assert!(!out.join("box").exists());
  }
}
