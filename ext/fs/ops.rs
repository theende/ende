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
use crate::verified::recheck_moved;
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
      err @ FsError::Moved(_) => {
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
/// changed in between. Windows keeps the unresolved check until its ops
/// are verified there.
const READ_RESOLVED: OpenAccessKind = if cfg!(windows) {
  OpenAccessKind::ReadNoFollow
} else {
  OpenAccessKind::Read
};

/// (Ende only.) As [`READ_RESOLVED`], for an op on a path's last component
/// itself (lstat, readLink): the folder holding it is resolved.
const READ_LEAF_RESOLVED: OpenAccessKind = if cfg!(windows) {
  OpenAccessKind::ReadNoFollow
} else {
  OpenAccessKind::ReadNoFollowLeaf
};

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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.mkdirSync()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  fs.mkdir_sync(&path, recursive, Some(mode))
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
        OpenAccessKind::WriteNoFollow,
        Some("Ende.mkdir()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  fs.mkdir_async(path.as_owned(), recursive, Some(mode))
    .await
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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.chmodSync()"),
    )?;
  ende_permissions::check_labelled_mode(
    ende_permissions::current_thread_label().as_ref(),
    Some(&path),
    mode,
  )?;
  let fs = state.borrow::<FileSystemRc>();
  fs.chmod_sync(&path, mode).context_path("chmod", &path)?;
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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.chmodSync()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  fs.chmod_sync(&path, mode).context_path("chmod", &path)?;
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
        OpenAccessKind::WriteNoFollow,
        Some("Ende.chmod()"),
      )?;
    ende_permissions::check_labelled_mode(
      ende_permissions::current_thread_label().as_ref(),
      Some(&path),
      mode,
    )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  fs.chmod_async(path.as_owned(), mode)
    .await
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
        OpenAccessKind::WriteNoFollow,
        Some("Ende.chmod()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  fs.chmod_async(path.as_owned(), mode)
    .await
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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.chownSync()"),
    )?;
  let fs = state.borrow::<FileSystemRc>();
  fs.chown_sync(&path, uid, gid)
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
        OpenAccessKind::WriteNoFollow,
        Some("Ende.chown()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };
  fs.chown_async(path.as_owned(), uid, gid)
    .await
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
  let path = Cow::Borrowed(Path::new(path));
  let path = if recursive {
    // Recursive remove descends into the whole tree, so it must use the strict
    // write check: a deny scope *inside* the requested path has to block the
    // operation. `check_open` uses partial-deny semantics and would let a
    // recursive delete bypass a denied descendant.
    state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_write(path, "Ende.removeSync()")?
  } else {
    state
      .borrow_mut::<ende_permissions::PermissionsContainer>()
      .check_write_partial(path, "Ende.removeSync()")?
  };

  let fs = state.borrow::<FileSystemRc>();
  fs.remove_sync(&path, recursive)
    .context_path("remove", &path)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_remove_async(
  state: Rc<RefCell<OpState>>,
  #[string] path: String,
  recursive: bool,
) -> Result<(), FsOpsError> {
  let (fs, path) = {
    let mut state = state.borrow_mut();
    let path = Cow::Owned(PathBuf::from(path));
    let path = if recursive {
      // Recursive remove descends into the whole tree, so it must use the
      // strict write check: a deny scope *inside* the requested path has to
      // block the operation. `check_open` uses partial-deny semantics and would
      // let a recursive delete bypass a denied descendant.
      state
        .borrow_mut::<ende_permissions::PermissionsContainer>()
        .check_write(path, "Ende.remove()")?
    } else {
      state
        .borrow_mut::<ende_permissions::PermissionsContainer>()
        .check_write_partial(path, "Ende.remove()")?
    };

    (state.borrow::<FileSystemRc>().clone(), path)
  };

  fs.remove_async(path.as_owned(), recursive)
    .await
    .context_path("remove", &path)?;

  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_copy_file_sync(
  state: &mut OpState,
  #[string] from: &str,
  #[string] to: &str,
) -> Result<(), FsOpsError> {
  let permissions =
    state.borrow_mut::<ende_permissions::PermissionsContainer>();
  let from = permissions.check_open(
    Cow::Borrowed(Path::new(from)),
    OpenAccessKind::Read,
    Some("Ende.copyFileSync()"),
  )?;
  let to = permissions.check_open(
    Cow::Borrowed(Path::new(to)),
    OpenAccessKind::WriteNoFollow,
    Some("Ende.copyFileSync()"),
  )?;

  let fs = state.borrow::<FileSystemRc>();
  check_labelled_copy(fs, &from, &to)?;
  fs.copy_file_sync(&from, &to)
    .context_two_path("copy", &from, &to)?;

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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.copyFile()"),
    )?;
    check_labelled_copy(state.borrow::<FileSystemRc>(), &from, &to)?;
    (state.borrow::<FileSystemRc>().clone(), from, to)
  };
  fs.copy_file_async(from.as_owned(), to.as_owned())
    .await
    .context_two_path("copy", &from, &to)?;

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
  let permissions =
    state.borrow_mut::<ende_permissions::PermissionsContainer>();
  let oldpath_requested = Path::new(oldpath);
  let oldpath = permissions.check_open(
    Cow::Borrowed(oldpath_requested),
    OpenAccessKind::ReadWriteNoFollow,
    Some("Ende.renameSync()"),
  )?;
  // Renaming a directory moves everything inside it, so a deny scope below
  // `oldpath` blocks the rename, as for a recursive remove: a write deny,
  // and a read deny too, or the denied files could be read at their new
  // place. Stricter than upstream Deno, which only checks `oldpath` itself.
  // `newpath` needs no read check: what lands there was readable already.
  permissions
    .check_write(Cow::Borrowed(oldpath_requested), "Ende.renameSync()")?;
  permissions
    .check_read(Cow::Borrowed(oldpath_requested), "Ende.renameSync()")?;
  let newpath_requested = Path::new(newpath);
  let newpath = permissions.check_open(
    Cow::Borrowed(newpath_requested),
    OpenAccessKind::WriteNoFollow,
    Some("Ende.renameSync()"),
  )?;
  check_labelled_rename(
    permissions,
    newpath_requested,
    &oldpath,
    &newpath,
    "Ende.renameSync()",
  )?;

  let fs = state.borrow::<FileSystemRc>();
  fs.rename_sync(&oldpath, &newpath)
    .context_two_path("rename", &oldpath, &newpath)?;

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
  mut attempt: impl FnMut(&CheckedPath) -> FsResult<T>,
) -> Result<FsResult<T>, FsOpsError> {
  match attempt(checked) {
    Err(FsError::Moved(real)) => {
      let real =
        recheck_moved(permissions, real, checked, access_kind, api_name)?;
      check_labelled_mode(&real, options)?;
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
  match attempt(checked.as_owned()).await {
    Err(FsError::Moved(real)) => {
      let real = recheck_moved(
        state
          .borrow()
          .borrow::<ende_permissions::PermissionsContainer>(),
        real,
        checked,
        access_kind,
        api_name,
      )?;
      Ok(attempt(real).await)
    }
    result => Ok(result),
  }
}

/// On an extension's or a sandbox's thread, a copy keeps its source's
/// mode, so an executable copied out of its own folder is refused as a
/// chmod would be. (Ende only.)
fn check_labelled_copy(
  fs: &FileSystemRc,
  from: &Path,
  to: &Path,
) -> Result<(), FsOpsError> {
  let label = ende_permissions::current_thread_label();
  if label.is_none() {
    return Ok(());
  }
  if let Some(mode) = fs
    .stat_sync(&CheckedPath::unsafe_new(Cow::Borrowed(from)))
    .ok()
    .map(|stat| stat.mode)
  {
    ende_permissions::check_labelled_mode(label.as_ref(), Some(to), mode)?;
  }
  Ok(())
}

/// On an extension's or a sandbox's thread a rename is checked as a move of
/// everything `oldpath` holds: `newpath` strictly too (a denied path inside
/// it denies it, as for `oldpath`), and nothing that configures or holds the
/// app moves in or out (`ende_permissions::check_labelled_rename`). The
/// app's own rename keeps upstream's check of `newpath` alone: it may move
/// what it may write anyway, and Deno does the same. (Ende only.)
fn check_labelled_rename(
  permissions: &ende_permissions::PermissionsContainer,
  newpath_requested: &Path,
  oldpath: &Path,
  newpath: &Path,
  api: &str,
) -> Result<(), FsOpsError> {
  let label = ende_permissions::current_thread_label();
  if label.is_none() {
    return Ok(());
  }
  permissions.check_write(Cow::Borrowed(newpath_requested), api)?;
  ende_permissions::check_labelled_rename(label.as_ref(), oldpath, newpath)?;
  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_rename_async(
  state: Rc<RefCell<OpState>>,
  #[string] oldpath: String,
  #[string] newpath: String,
) -> Result<(), FsOpsError> {
  let (fs, oldpath, newpath) = {
    let mut state = state.borrow_mut();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    let oldpath_requested = PathBuf::from(oldpath);
    let oldpath = permissions.check_open(
      Cow::Owned(oldpath_requested.clone()),
      OpenAccessKind::ReadWriteNoFollow,
      Some("Ende.rename()"),
    )?;
    // See op_fs_rename_sync: a deny scope below `oldpath` blocks the rename.
    permissions
      .check_write(Cow::Borrowed(&oldpath_requested), "Ende.rename()")?;
    permissions.check_read(Cow::Owned(oldpath_requested), "Ende.rename()")?;
    let newpath_requested = PathBuf::from(newpath);
    let newpath = permissions.check_open(
      Cow::Owned(newpath_requested.clone()),
      OpenAccessKind::WriteNoFollow,
      Some("Ende.rename()"),
    )?;
    check_labelled_rename(
      permissions,
      &newpath_requested,
      &oldpath,
      &newpath,
      "Ende.rename()",
    )?;
    (state.borrow::<FileSystemRc>().clone(), oldpath, newpath)
  };

  fs.rename_async(oldpath.as_owned(), newpath.as_owned())
    .await
    .context_two_path("rename", &oldpath, &newpath)?;

  Ok(())
}

#[op2(fast, stack_trace)]
pub fn op_fs_link_sync(
  state: &mut OpState,
  #[string] oldpath: &str,
  #[string] newpath: &str,
) -> Result<(), FsOpsError> {
  let permissions =
    state.borrow_mut::<ende_permissions::PermissionsContainer>();
  let oldpath = permissions.check_open(
    Cow::Borrowed(Path::new(oldpath)),
    OpenAccessKind::ReadWriteNoFollow,
    Some("Ende.linkSync()"),
  )?;
  let newpath = permissions.check_open(
    Cow::Borrowed(Path::new(newpath)),
    OpenAccessKind::WriteNoFollow,
    Some("Ende.linkSync()"),
  )?;
  ende_permissions::check_labelled_link(
    ende_permissions::current_thread_label().as_ref(),
    &oldpath,
    &newpath,
  )?;

  let fs = state.borrow::<FileSystemRc>();
  fs.link_sync(&oldpath, &newpath)
    .context_two_path("link", &oldpath, &newpath)?;

  Ok(())
}

#[op2(stack_trace)]
pub async fn op_fs_link_async(
  state: Rc<RefCell<OpState>>,
  #[string] oldpath: String,
  #[string] newpath: String,
) -> Result<(), FsOpsError> {
  let (fs, oldpath, newpath) = {
    let mut state = state.borrow_mut();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    let oldpath = permissions.check_open(
      Cow::Owned(PathBuf::from(oldpath)),
      OpenAccessKind::ReadWriteNoFollow,
      Some("Ende.link()"),
    )?;
    let newpath = permissions.check_open(
      Cow::Owned(PathBuf::from(newpath)),
      OpenAccessKind::WriteNoFollow,
      Some("Ende.link()"),
    )?;
    ende_permissions::check_labelled_link(
      ende_permissions::current_thread_label().as_ref(),
      &oldpath,
      &newpath,
    )?;
    (state.borrow::<FileSystemRc>().clone(), oldpath, newpath)
  };

  fs.link_async(oldpath.as_owned(), newpath.as_owned())
    .await
    .context_two_path("link", &oldpath, &newpath)?;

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

#[op2(stack_trace)]
pub fn op_fs_symlink_sync(
  state: &mut OpState,
  #[string] oldpath: &str,
  #[string] newpath: &str,
  #[serde] file_type: Option<FsFileType>,
) -> Result<(), FsOpsError> {
  let permissions =
    state.borrow_mut::<ende_permissions::PermissionsContainer>();
  check_symlink_permissions(permissions, "Ende.symlinkSync()")?;

  // PERMISSIONS: ok because we verified --allow-write and --allow-read above
  let oldpath = CheckedPath::unsafe_new(Cow::Borrowed(Path::new(oldpath)));
  let newpath = CheckedPath::unsafe_new(Cow::Borrowed(Path::new(newpath)));

  let fs = state.borrow::<FileSystemRc>();
  fs.symlink_sync(&oldpath, &newpath, file_type)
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
  let fs = {
    let mut state = state.borrow_mut();
    let permissions =
      state.borrow_mut::<ende_permissions::PermissionsContainer>();
    check_symlink_permissions(permissions, "Ende.symlink()")?;
    state.borrow::<FileSystemRc>().clone()
  };

  // PERMISSIONS: ok because we verified --allow-write and --allow-read above
  let oldpath = CheckedPathBuf::unsafe_new(PathBuf::from(&oldpath));
  let newpath = CheckedPathBuf::unsafe_new(PathBuf::from(&newpath));

  fs.symlink_async(oldpath.clone(), newpath.clone(), file_type)
    .await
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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.truncateSync()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  fs.truncate_sync(&path, len)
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
        OpenAccessKind::WriteNoFollow,
        Some("Ende.truncate()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  fs.truncate_async(path.as_owned(), len)
    .await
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
      OpenAccessKind::WriteNoFollow,
      Some("Ende.utime()"),
    )?;

  let fs = state.borrow::<FileSystemRc>();
  fs.utime_sync(&path, atime_secs, atime_nanos, mtime_secs, mtime_nanos)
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
        OpenAccessKind::WriteNoFollow,
        Some("Ende.utime()"),
      )?;
    (state.borrow::<FileSystemRc>().clone(), path)
  };

  fs.utime_async(
    path.as_owned(),
    atime_secs,
    atime_nanos,
    mtime_secs,
    mtime_nanos,
  )
  .await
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
    // PERMISSIONS: this is ok because we verified the directory above
    let path = CheckedPath::unsafe_new(Cow::Owned(path));
    match fs.mkdir_sync(&path, false, Some(0o700)) {
      Ok(_) => {
        // PERMISSIONS: ensure the absolute path is not leaked
        let path =
          strip_dir_prefix(&dir, dir_arg.as_deref(), path.into_owned_path())?;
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
  let (dir, fs) =
    make_temp_check_async(state, dir_arg.as_deref(), "Ende.makeTempDir()")?;

  let mut rng = thread_rng();

  const MAX_TRIES: u32 = 10;
  for _ in 0..MAX_TRIES {
    let path = tmp_name(&mut rng, &dir, prefix.as_deref(), suffix.as_deref())?;
    // PERMISSIONS: ok because we verified the directory above
    let path = CheckedPathBuf::unsafe_new(path);
    match fs
      .clone()
      .mkdir_async(path.clone(), false, Some(0o700))
      .await
    {
      Ok(_) => {
        // PERMISSIONS: ensure the absolute path is not leaked
        let path =
          strip_dir_prefix(&dir, dir_arg.as_deref(), path.into_path_buf())?;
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

/// Checks `path`, a temp file's name in a folder `make_temp_check_*`
/// checked, by its own name (blind when the folder is the temp dir): so
/// it is created where that check resolved it (see `verified`), not in a
/// folder swapped in since, and a sandbox may not create a code file
/// outside its own folder. (Ende only.)
fn make_temp_check_name<'a>(
  permissions: &ende_permissions::PermissionsContainer,
  path: &'a Path,
  blind: bool,
  api_name: &str,
) -> Result<CheckedPath<'a>, FsOpsError> {
  let path = Cow::Borrowed(path);
  Ok(if blind {
    permissions.check_open_blind(
      path,
      OpenAccessKind::Write,
      "TMP",
      Some(api_name),
    )?
  } else {
    permissions.check_open(path, OpenAccessKind::Write, Some(api_name))?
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
      FsError::Moved(_) => {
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

#[cfg(all(test, unix))]
#[allow(
  clippy::disallowed_types,
  reason = "PermissionsContainer takes a std Arc"
)]
mod tests {
  use std::sync::Arc;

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
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_moved_executable_create_is_checked_where_it_led() {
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
}
