// Copyright 2018-2026 the Deno authors. MIT license.

mod interface;
mod ops;
mod root;
mod root_ops;
#[cfg(all(test, unix))]
mod root_proptest;
mod std_fs;
pub mod verified;

pub use ende_io::fs::FsError;
pub use ende_maybe_sync as sync;
pub use ende_maybe_sync::MaybeSend;
pub use ende_maybe_sync::MaybeSync;

pub use crate::interface::FileSystem;
pub use crate::interface::FileSystemRc;
pub use crate::interface::FsDirEntry;
pub use crate::interface::FsFileType;
pub use crate::interface::FsReadDir;
pub use crate::interface::FsReadDirRc;
pub use crate::interface::OpenOptions;
pub use crate::interface::SourceLink;
pub use crate::ops::FsOpsError;
pub use crate::ops::FsOpsErrorKind;
pub use crate::ops::OperationError;
use crate::ops::*;
pub use crate::root::FsRoot;
pub use crate::root::FsRootError;
pub use crate::root::is_windows_device_name;
pub use crate::root::real_path_of_file;
pub use crate::root::split_parent;
pub use crate::root_ops::write_root_folder;
use crate::root_ops::*;
pub use crate::std_fs::RealFs;
pub use crate::std_fs::open_options_for_checked_path;

pub const UNSTABLE_FEATURE_NAME: &str = "fs";

ende_core::extension!(ende_fs,
  deps = [ ende_web ],
  ops = [
    op_fs_cwd,
    op_fs_umask,
    op_fs_chdir,

    op_fs_open_sync,
    op_fs_open_async,
    op_fs_mkdir_sync,
    op_fs_mkdir_async,
    op_fs_chmod_sync,
    op_fs_chmod_async,
    op_fs_chown_sync,
    op_fs_chown_async,
    op_fs_remove_sync,
    op_fs_remove_async,
    op_fs_copy_file_sync,
    op_fs_copy_file_async,
    op_fs_stat_sync,
    op_fs_stat_async,
    op_fs_lstat_sync,
    op_fs_lstat_async,
    op_fs_realpath_sync,
    op_fs_realpath_async,
    op_fs_read_dir_sync,
    op_fs_read_dir_async,
    op_fs_read_dir_async_next,
    op_fs_rename_sync,
    op_fs_rename_async,
    op_fs_link_sync,
    op_fs_link_async,
    op_fs_symlink_sync,
    op_fs_symlink_async,
    op_fs_read_link_sync,
    op_fs_read_link_async,
    op_fs_truncate_sync,
    op_fs_truncate_async,
    op_fs_utime_sync,
    op_fs_utime_async,
    op_fs_make_temp_dir_sync,
    op_fs_make_temp_dir_async,
    op_fs_make_temp_file_sync,
    op_fs_make_temp_file_async,
    op_fs_write_file_sync,
    op_fs_write_file_async,
    op_fs_read_file_sync,
    op_fs_read_file_async,
    op_fs_read_file_text_sync,
    op_fs_read_file_text_async,

    op_fs_seek_sync,
    op_fs_seek_async,
    op_fs_file_sync_data_sync,
    op_fs_file_sync_data_async,
    op_fs_file_sync_sync,
    op_fs_file_sync_async,
    op_fs_file_stat_sync,
    op_fs_file_stat_async,
    op_fs_fchmod_async,
    op_fs_fchmod_sync,
    op_fs_fchown_async,
    op_fs_fchown_sync,
    op_fs_flock_async,
    op_fs_flock_sync,
    op_fs_flock_try_async,
    op_fs_flock_try_sync,
    op_fs_funlock_async,
    op_fs_funlock_sync,
    op_fs_ftruncate_sync,
    op_fs_file_truncate_async,
    op_fs_futime_sync,
    op_fs_futime_async,

    op_fs_root_dup,
    op_fs_root_open_sync,
    op_fs_root_open_async,
    op_fs_root_open_root_sync,
    op_fs_root_open_root_async,
    op_fs_root_open_file_sync,
    op_fs_root_open_file_async,
    op_fs_root_read_file_sync,
    op_fs_root_read_file_async,
    op_fs_root_read_text_file_sync,
    op_fs_root_read_text_file_async,
    op_fs_root_write_file_sync,
    op_fs_root_write_file_async,
    op_fs_root_mkdir_sync,
    op_fs_root_mkdir_async,
    op_fs_root_remove_sync,
    op_fs_root_remove_async,
    op_fs_root_stat_sync,
    op_fs_root_stat_async,
    op_fs_root_lstat_sync,
    op_fs_root_lstat_async,
    op_fs_root_read_dir_sync,
    op_fs_root_read_dir_async,
    op_fs_root_rename_sync,
    op_fs_root_rename_async,

  ],
  lazy_loaded_js = [ "30_fs.js" ],
  options = {
    fs: FileSystemRc,
  },
  state = |state, options| {
    state.put(options.fs);
  },
);
