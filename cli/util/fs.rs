// Copyright 2018-2026 the Deno authors. MIT license.

use std::io::Error;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

use ende_config::glob::FileCollector;
use ende_config::glob::FilePatterns;
use ende_config::glob::PathOrPattern;
use ende_config::glob::PathOrPatternSet;
use ende_config::glob::WalkEntry;
use ende_core::ModuleSpecifier;
use ende_core::anyhow::anyhow;
use ende_core::error::AnyError;
use sys_traits::FsMetadataValue;
use sys_traits::PathsInErrorsExt;

use super::progress_bar::UpdateGuard;
use crate::sys::CliSys;

/// Creates a std::fs::File handling if the parent does not exist.
pub fn create_file(file_path: &Path) -> std::io::Result<std::fs::File> {
  match std::fs::File::create(file_path) {
    Ok(file) => Ok(file),
    Err(err) => {
      if err.kind() == ErrorKind::NotFound {
        let Some(parent_dir_path) = file_path.parent() else {
          return Err(add_file_context_to_err(file_path, err));
        };
        match std::fs::create_dir_all(parent_dir_path) {
          Ok(()) => {
            return std::fs::File::create(file_path)
              .map_err(|err| add_file_context_to_err(file_path, err));
          }
          Err(create_err) => {
            if !parent_dir_path.exists() {
              return Err(Error::new(
                create_err.kind(),
                format!(
                  "{:#} (for '{}')\nCheck the permission of the directory.",
                  create_err,
                  parent_dir_path.display()
                ),
              ));
            }
          }
        }
      }
      Err(add_file_context_to_err(file_path, err))
    }
  }
}

/// (Ende only.) Replaces a file the user owns, such as ende.json, atomically:
/// the data goes to a new temporary file in the same folder (created with
/// `create_new`, so nothing there is ever reused), which then replaces the
/// file, so a crash or a reader never sees half of it.
///
/// A symlink is followed: its target is replaced and the symlink stays. On
/// Unix the file keeps its permission bits (a new file gets 0o644 less the
/// umask), and, when Ende runs as root, its owner and group; setuid and
/// setgid are kept only while the owner and group are. On Windows the file
/// is replaced with `ReplaceFileW`, which keeps its attributes and ACL.
pub fn atomic_write_user_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
  write_user_file(path, data, false)
}

/// (Ende only.) [`atomic_write_user_file`] for `ende fmt`, which writes in
/// place where replacing the file would break something: a file with more
/// than one hard link (Unix), or in a folder it can't create files in.
pub fn write_formatted_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
  write_user_file(path, data, true)
}

fn write_user_file(
  path: &Path,
  data: &[u8],
  in_place_fallback: bool,
) -> std::io::Result<()> {
  use std::io::Write;

  let path = if path.is_symlink() {
    canonicalize_path(path)?
  } else {
    path.to_path_buf()
  };
  let metadata = std::fs::metadata(&path).ok();
  #[cfg(unix)]
  if in_place_fallback
    && let Some(metadata) = &metadata
    && std::os::unix::fs::MetadataExt::nlink(metadata) > 1
  {
    return std::fs::write(&path, data);
  }
  let mut options = std::fs::OpenOptions::new();
  options.write(true).create_new(true);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::PermissionsExt;
    options.mode(
      metadata
        .as_ref()
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0o644),
    );
  }
  // Each attempt gets a new temporary name.
  let created = with_retries(|| {
    let temp_path = deno_path_util::get_atomic_path(&CliSys::default(), &path);
    match options.open(&temp_path) {
      Ok(file) => Ok(Some((temp_path, file))),
      // A folder that can't be written won't become writable by waiting.
      Err(err)
        if in_place_fallback
          && metadata.is_some()
          && matches!(
            err.kind(),
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
          ) =>
      {
        Ok(None)
      }
      Err(err) => Err(err),
    }
  })
  .map_err(|err| add_file_context_to_err(&path, err))?;
  let Some((temp_path, mut file)) = created else {
    return std::fs::write(&path, data);
  };
  let result = (|| {
    file.write_all(data)?;
    #[cfg(unix)]
    if let Some(metadata) = &metadata {
      restore_unix_owner_and_mode(&file, metadata)?;
    }
    drop(file);
    with_retries_unless(|| replace_file(&temp_path, &path), keeps_temp_file)
  })();
  match result {
    Ok(()) => Ok(()),
    // The file may be gone already, and the new content is only in the
    // temporary file: keep it, and say where it is.
    Err(err) if keeps_temp_file(&err) => Err(Error::new(
      err.kind(),
      format!(
        "{err:#} (for '{}'; the new content is in '{}')",
        path.display(),
        temp_path.display()
      ),
    )),
    Err(err) => {
      let _ = std::fs::remove_file(&temp_path);
      Err(add_file_context_to_err(&path, err))
    }
  }
}

/// Whether a failed replace may have left the new content only in the
/// temporary file: `ReplaceFileW`'s `ERROR_UNABLE_TO_MOVE_REPLACEMENT` and
/// `ERROR_UNABLE_TO_MOVE_REPLACEMENT_2`, after which the replaced file may
/// already be gone or renamed.
fn keeps_temp_file(err: &Error) -> bool {
  cfg!(windows) && matches!(err.raw_os_error(), Some(1176 | 1177))
}

/// Retries `f` up to five times, as `atomic_write_file_with_retries` does:
/// on Windows, a file an antivirus, indexer or editor holds for a moment
/// can't be created or replaced.
fn with_retries<T>(
  f: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
  with_retries_unless(f, |_| false)
}

/// [`with_retries`], except for errors `stop` says not to retry.
fn with_retries_unless<T>(
  mut f: impl FnMut() -> std::io::Result<T>,
  stop: impl Fn(&Error) -> bool,
) -> std::io::Result<T> {
  let mut count = 0;
  loop {
    match f() {
      Ok(value) => return Ok(value),
      Err(err) => {
        if count >= 5 || stop(&err) {
          return Err(err);
        }
        count += 1;
        let sleep_ms = std::cmp::min(50, 10 * count);
        std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
      }
    }
  }
}

/// Gives the new file the owner and group (when running as root) and the
/// permission bits of the one it replaces; setuid and setgid only if the
/// owner and group are the same.
#[cfg(unix)]
fn restore_unix_owner_and_mode(
  file: &std::fs::File,
  old: &std::fs::Metadata,
) -> std::io::Result<()> {
  use std::os::unix::fs::MetadataExt;
  use std::os::unix::fs::PermissionsExt;

  // SAFETY: libc call without arguments
  if unsafe { libc::geteuid() } == 0 {
    std::os::unix::fs::fchown(file, Some(old.uid()), Some(old.gid()))?;
  }
  let new = file.metadata()?;
  let same_owner = new.uid() == old.uid() && new.gid() == old.gid();
  let bits = if same_owner { 0o7777 } else { 0o1777 };
  file.set_permissions(std::fs::Permissions::from_mode(
    old.permissions().mode() & bits,
  ))
}

#[cfg(not(windows))]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
  std::fs::rename(from, to)
}

/// `ReplaceFileW` keeps the replaced file's attributes and ACL; a file that
/// doesn't exist yet is renamed into place.
#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
  use std::os::windows::ffi::OsStrExt;

  use windows_sys::Win32::Storage::FileSystem::REPLACEFILE_IGNORE_MERGE_ERRORS;
  use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

  if !to.exists() {
    return std::fs::rename(from, to);
  }
  let wide = |path: &Path| {
    path
      .as_os_str()
      .encode_wide()
      .chain(std::iter::once(0))
      .collect::<Vec<u16>>()
  };
  let to_wide = wide(to);
  let from_wide = wide(from);
  // SAFETY: both strings are NUL-terminated and outlive the call; the
  // optional arguments are null.
  let ok = unsafe {
    ReplaceFileW(
      to_wide.as_ptr(),
      from_wide.as_ptr(),
      std::ptr::null(),
      REPLACEFILE_IGNORE_MERGE_ERRORS,
      std::ptr::null(),
      std::ptr::null(),
    )
  };
  if ok == 0 {
    Err(std::io::Error::last_os_error())
  } else {
    Ok(())
  }
}

fn add_file_context_to_err(file_path: &Path, err: Error) -> Error {
  Error::new(
    err.kind(),
    format!("{:#} (for '{}')", err, file_path.display()),
  )
}

/// Similar to `std::fs::canonicalize()` but strips UNC prefixes on Windows.
pub fn canonicalize_path(path: &Path) -> Result<PathBuf, Error> {
  #[allow(clippy::disallowed_methods, reason = "implementation")]
  Ok(deno_path_util::strip_unc_prefix(path.canonicalize()?))
}

/// Canonicalizes a path which might be non-existent by going up the
/// ancestors until it finds a directory that exists, canonicalizes
/// that path, then adds back the remaining path components.
///
/// Note: When using this, you should be aware that a symlink may
/// subsequently be created along this path by some other code.
pub fn canonicalize_path_maybe_not_exists(
  path: &Path,
) -> Result<PathBuf, Error> {
  deno_path_util::fs::canonicalize_path_maybe_not_exists(
    &CliSys::default(),
    path,
  )
}

pub struct CollectSpecifiersOptions {
  pub file_patterns: FilePatterns,
  pub vendor_folder: Option<PathBuf>,
  /// Whether to include paths that are specified even if they're ignored.
  pub include_ignored_specified: bool,
}

/// Collects module specifiers that satisfy the given predicate as a file path, by recursively walking `include`.
/// Specifiers that start with http and https are left intact.
/// Note: This ignores all .git and node_modules folders.
pub fn collect_specifiers(
  options: CollectSpecifiersOptions,
  predicate: impl Fn(WalkEntry) -> bool,
) -> Result<Vec<ModuleSpecifier>, AnyError> {
  let CollectSpecifiersOptions {
    mut file_patterns,
    vendor_folder,
    include_ignored_specified: always_include_specified,
  } = options;
  let mut prepared = vec![];

  // break out the remote specifiers and explicitly specified paths
  if let Some(include_mut) = &mut file_patterns.include {
    let includes = std::mem::take(include_mut);
    let path_or_patterns = includes.into_path_or_patterns();
    let mut result = Vec::with_capacity(path_or_patterns.len());
    for path_or_pattern in path_or_patterns {
      match path_or_pattern {
        PathOrPattern::Path(path) => {
          if path.is_dir() {
            result.push(PathOrPattern::Path(path));
          } else if always_include_specified
            || !file_patterns.exclude.matches_path(&path)
          {
            let url = specifier_from_file_path(&path)?;
            prepared.push(url);
          }
        }
        PathOrPattern::NegatedPath(path) => {
          // add it back
          result.push(PathOrPattern::NegatedPath(path));
        }
        PathOrPattern::RemoteUrl(remote_url) => {
          prepared.push(remote_url);
        }
        PathOrPattern::Pattern(pattern) => {
          // add it back
          result.push(PathOrPattern::Pattern(pattern));
        }
      }
    }
    *include_mut = PathOrPatternSet::new(result);
  }

  let collected_files = FileCollector::new(predicate)
    .ignore_git_folder()
    .ignore_node_modules()
    .set_vendor_folder(vendor_folder)
    .collect_file_patterns(&CliSys::default(), &file_patterns);
  let mut collected_files_as_urls = collected_files
    .iter()
    .map(|f| specifier_from_file_path(f).unwrap())
    .collect::<Vec<ModuleSpecifier>>();

  collected_files_as_urls.sort();
  prepared.extend(collected_files_as_urls);

  Ok(prepared)
}

/// Asynchronously removes a directory and all its descendants, but does not error
/// when the directory does not exist.
pub async fn remove_dir_all_if_exists(path: &Path) -> std::io::Result<()> {
  let result = tokio::fs::remove_dir_all(path).await;
  match result {
    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
    _ => result,
  }
}

pub fn specifier_from_file_path(
  path: &Path,
) -> Result<ModuleSpecifier, AnyError> {
  ModuleSpecifier::from_file_path(path)
    .map_err(|_| anyhow!("Invalid file path '{}'", path.display()))
}

#[derive(Default)]
pub struct FsCleaner {
  pub files_removed: u64,
  pub dirs_removed: u64,
  pub bytes_removed: u64,
  /// Paths that could not be removed, along with the error encountered. The
  /// cleaner is best-effort: a single locked or read-only file (for example a
  /// cache database held open by a running Ende process) should not abort the
  /// entire clean, so failures are collected here and reported afterwards.
  pub failed: Vec<(PathBuf, std::io::Error)>,
  pub progress_guard: Option<UpdateGuard>,
}

impl FsCleaner {
  pub fn new(progress_guard: Option<UpdateGuard>) -> Self {
    Self {
      files_removed: 0,
      dirs_removed: 0,
      bytes_removed: 0,
      failed: Vec::new(),
      progress_guard,
    }
  }

  pub fn rm_rf(&mut self, path: &Path) -> Result<(), std::io::Error> {
    let sys = CliSys::default();
    let sys = sys.with_paths_in_errors();
    for entry in walkdir::WalkDir::new(path).contents_first(true) {
      let entry = match entry {
        Ok(entry) => entry,
        Err(err) => {
          // Record the path we failed to walk (e.g. permission denied) and
          // keep going so the rest of the tree is still cleaned.
          if let Some(path) = err.path().map(Path::to_path_buf) {
            let err = err
              .into_io_error()
              .unwrap_or_else(|| std::io::Error::other("failed to walk path"));
            self.failed.push((path, err));
          }
          continue;
        }
      };

      if entry.file_type().is_dir() {
        // A directory only fails to be removed when one of its children could
        // not be removed, which we already record below, so swallow the error
        // here rather than reporting the same cause twice.
        if sys.fs_remove_dir_all(entry.path()).is_ok() {
          self.dirs_removed += 1;
        }
        self.update_progress();
      } else {
        self.remove_file(entry.path(), entry.metadata().ok())?;
      }
    }

    Ok(())
  }

  /// Accumulates the file/directory counts and byte size that [`Self::rm_rf`]
  /// would remove for `path`, without removing anything. Used for `--dry-run`.
  pub fn tally(&mut self, path: &Path) -> Result<(), std::io::Error> {
    for entry in walkdir::WalkDir::new(path).contents_first(true) {
      let entry = entry.map_err(std::io::Error::other)?;
      if entry.file_type().is_dir() {
        self.dirs_removed += 1;
      } else {
        if let Ok(meta) = entry.metadata() {
          self.bytes_removed += meta.len();
        }
        self.files_removed += 1;
      }
      self.update_progress();
    }

    Ok(())
  }

  pub fn remove_file(
    &mut self,
    path: &Path,
    meta: Option<std::fs::Metadata>,
  ) -> Result<(), std::io::Error> {
    match remove_file_or_symlink(&CliSys::default(), path) {
      Ok(()) => {
        if let Some(meta) = meta {
          self.bytes_removed += meta.len();
        }
        self.files_removed += 1;
        self.update_progress();
        Ok(())
      }
      Err(err) => {
        // Best-effort: keep cleaning the rest of the cache and surface the
        // locked path to the user afterwards.
        self.failed.push((path.to_path_buf(), err));
        Ok(())
      }
    }
  }

  fn update_progress(&self) {
    if let Some(pg) = &self.progress_guard {
      pg.set_position(self.files_removed + self.dirs_removed);
    }
  }
}

pub fn remove_file_or_symlink<
  TSys: sys_traits::BaseFsRemoveFile
    + sys_traits::BaseFsRemoveDir
    + sys_traits::BaseFsMetadata,
>(
  sys: &TSys,
  path: &Path,
) -> Result<(), Error> {
  let sys = sys.with_paths_in_errors();
  match sys.fs_remove_file(path) {
    Err(e) => {
      if sys_traits::impls::is_windows()
        && let Ok(meta) = sys.fs_symlink_metadata(path)
        && meta.file_type().is_symlink()
      {
        sys.fs_remove_dir(path)?;
        return Ok(());
      }
      Err(e)
    }
    _ => Ok(()),
  }
}

#[cfg(test)]
mod tests {
  use pretty_assertions::assert_eq;
  use test_util::PathRef;
  use test_util::TempDir;

  use super::*;

  fn entries(dir: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(dir)
      .unwrap()
      .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
      .collect::<Vec<_>>();
    names.sort();
    names
  }

  // `ende test --junit-path ""` hands this an empty path, which has no parent.
  #[test]
  fn create_file_with_an_empty_path_is_an_error() {
    let err = create_file(Path::new("")).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
  }

  #[test]
  fn create_file_creates_missing_parents() {
    let dir = TempDir::new();
    let file = dir.path().join("a").join("b").join("out.xml");
    create_file(file.as_path()).unwrap();
    assert!(file.as_path().is_file());
  }

  // (Ende only.) The file is replaced, its mode kept, a symlink to it kept,
  // and no temporary file is left.
  #[cfg(unix)]
  #[test]
  fn atomic_write_user_file_replaces_through_a_symlink() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let dir = dir.path().as_path();
    std::fs::create_dir(dir.join("real")).unwrap();
    let target = dir.join("real").join("ende.json");
    std::fs::write(&target, "{}").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))
      .unwrap();
    std::os::unix::fs::symlink(&target, dir.join("ende.json")).unwrap();

    atomic_write_user_file(&dir.join("ende.json"), b"{ \"a\": 1 }").unwrap();
    assert!(dir.join("ende.json").is_symlink());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "{ \"a\": 1 }");
    assert_eq!(
      std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
      0o600
    );
    assert_eq!(entries(&dir.join("real")), vec!["ende.json"]);
  }

  // (Ende only.) A replace that keeps failing gives up after the retries
  // and leaves no temporary file.
  #[test]
  fn atomic_write_user_file_cleans_up_when_it_fails() {
    let dir = TempDir::new();
    let dir = dir.path().as_path();
    // A folder can't be replaced by a file.
    std::fs::create_dir(dir.join("ende.json")).unwrap();
    std::fs::write(dir.join("ende.json").join("x"), "").unwrap();
    assert!(atomic_write_user_file(&dir.join("ende.json"), b"{}").is_err());
    assert_eq!(entries(dir), vec!["ende.json"]);
  }

  // (Ende only.) An error the caller says not to retry ends at once.
  #[test]
  fn with_retries_unless_stops_when_told() {
    let mut calls = 0;
    let result: std::io::Result<()> = with_retries_unless(
      || {
        calls += 1;
        Err(std::io::Error::other("gone"))
      },
      |_| true,
    );
    assert!(result.is_err());
    assert_eq!(calls, 1);
  }

  // (Ende only.) Retries until the operation works, at most five times.
  #[test]
  fn with_retries_retries_five_times() {
    let mut calls = 0;
    let result = with_retries(|| {
      calls += 1;
      if calls < 3 {
        Err(std::io::Error::other("busy"))
      } else {
        Ok(calls)
      }
    });
    assert_eq!(result.unwrap(), 3);
    let mut calls = 0;
    let result: std::io::Result<()> = with_retries(|| {
      calls += 1;
      Err(std::io::Error::other("busy"))
    });
    assert!(result.is_err());
    assert_eq!(calls, 6);
  }

  #[test]
  fn test_collect_specifiers() {
    fn create_files(dir_path: &PathRef, files: &[&str]) {
      dir_path.create_dir_all();
      for f in files {
        dir_path.join(f).write("");
      }
    }

    // dir.ts
    // ├── a.ts
    // ├── b.js
    // ├── child
    // │   ├── e.mjs
    // │   ├── f.mjsx
    // │   ├── .foo.TS
    // │   └── README.md
    // ├── c.tsx
    // ├── d.jsx
    // └── ignore
    //     ├── g.d.ts
    //     └── .gitignore

    let t = TempDir::new();

    let root_dir_path = t.path().join("dir.ts");
    let root_dir_files = ["a.ts", "b.js", "c.tsx", "d.jsx"];
    create_files(&root_dir_path, &root_dir_files);

    let child_dir_path = root_dir_path.join("child");
    let child_dir_files = ["e.mjs", "f.mjsx", ".foo.TS", "README.md"];
    create_files(&child_dir_path, &child_dir_files);

    let ignore_dir_path = root_dir_path.join("ignore");
    let ignore_dir_files = ["g.d.ts", ".gitignore"];
    create_files(&ignore_dir_path, &ignore_dir_files);

    let predicate = |e: WalkEntry| {
      // exclude dotfiles
      e.path
        .file_name()
        .and_then(|f| f.to_str())
        .map(|f| !f.starts_with('.'))
        .unwrap_or(false)
    };

    let result = collect_specifiers(
      CollectSpecifiersOptions {
        file_patterns: FilePatterns {
          base: root_dir_path.to_path_buf(),
          include: Some(
            PathOrPatternSet::from_include_relative_path_or_patterns(
              root_dir_path.as_path(),
              &[
                "http://localhost:8080".to_string(),
                "./".to_string(),
                "https://localhost:8080".to_string(),
              ],
            )
            .unwrap(),
          ),
          exclude: PathOrPatternSet::new(vec![PathOrPattern::Path(
            ignore_dir_path.to_path_buf(),
          )]),
        },
        vendor_folder: None,
        include_ignored_specified: false,
      },
      predicate,
    )
    .unwrap();

    let root_dir_url = ModuleSpecifier::from_file_path(&root_dir_path)
      .unwrap()
      .to_string();
    let expected = vec![
      "http://localhost:8080/".to_string(),
      "https://localhost:8080/".to_string(),
      format!("{root_dir_url}/a.ts"),
      format!("{root_dir_url}/b.js"),
      format!("{root_dir_url}/c.tsx"),
      format!("{root_dir_url}/child/README.md"),
      format!("{root_dir_url}/child/e.mjs"),
      format!("{root_dir_url}/child/f.mjsx"),
      format!("{root_dir_url}/d.jsx"),
    ];

    assert_eq!(
      result
        .into_iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>(),
      expected
    );

    let scheme = if cfg!(target_os = "windows") {
      "file:///"
    } else {
      "file://"
    };
    let result = collect_specifiers(
      CollectSpecifiersOptions {
        file_patterns: FilePatterns {
          base: root_dir_path.to_path_buf(),
          include: Some(PathOrPatternSet::new(vec![
            PathOrPattern::new(&format!(
              "{}{}",
              scheme,
              root_dir_path.join("child").to_string().replace('\\', "/")
            ))
            .unwrap(),
          ])),
          exclude: Default::default(),
        },
        vendor_folder: None,
        include_ignored_specified: false,
      },
      predicate,
    )
    .unwrap();

    let expected = vec![
      format!("{root_dir_url}/child/README.md"),
      format!("{root_dir_url}/child/e.mjs"),
      format!("{root_dir_url}/child/f.mjsx"),
    ];

    assert_eq!(
      result
        .into_iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>(),
      expected
    );
  }
}
