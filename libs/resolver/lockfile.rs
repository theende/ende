// Copyright 2018-2026 the Deno authors. MIT license.

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::Error as AnyError;
use capacity_builder::StringBuilder;
use deno_error::JsErrorBox;
use deno_path_util::fs::atomic_write_file_with_retries;
use deno_semver::package::PackageNv;
use ende_config::workspace::Workspace;
use ende_lockfile::Lockfile;
use ende_lockfile::LockfileContent;
use ende_lockfile::WorkspaceMemberConfig;
use parking_lot::Mutex;
use parking_lot::MutexGuard;

/// Ende doesn't support npm packages, so npm entries in lockfiles written by
/// older versions are discarded. When upgrading an old lockfile format, the
/// npm package info the upgrade asks for is irrelevant, so empty info is
/// returned for each package.
pub struct NoNpmPackageInfoProvider;

#[async_trait::async_trait(?Send)]
impl ende_lockfile::NpmPackageInfoProvider for NoNpmPackageInfoProvider {
  async fn get_npm_package_info(
    &self,
    values: &[PackageNv],
  ) -> Result<
    Vec<ende_lockfile::Lockfile5NpmInfo>,
    Box<dyn std::error::Error + Send + Sync>,
  > {
    Ok(vec![Default::default(); values.len()])
  }
}

#[derive(Debug)]
pub struct LockfileReadFromPathOptions {
  pub file_path: PathBuf,
  pub frozen: bool,
  /// Causes the lockfile to only be read from, but not written to.
  pub skip_write: bool,
}

#[sys_traits::auto_impl]
pub trait LockfileSys:
  deno_path_util::fs::AtomicWriteFileWithRetriesSys
  + sys_traits::FsRead
  + sys_traits::FsCanonicalize
  + std::fmt::Debug
{
}

pub struct Guard<'a, T> {
  guard: MutexGuard<'a, T>,
}

impl<T> std::ops::Deref for Guard<'_, T> {
  type Target = T;

  fn deref(&self) -> &Self::Target {
    &self.guard
  }
}

impl<T> std::ops::DerefMut for Guard<'_, T> {
  fn deref_mut(&mut self) -> &mut Self::Target {
    &mut self.guard
  }
}

#[derive(Debug, Clone)]
pub struct LockfileFlags {
  pub no_lock: bool,
  pub frozen_lockfile: Option<bool>,
  pub lock: Option<PathBuf>,
  pub skip_write: bool,
  pub no_config: bool,
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum LockfileWriteError {
  #[class(inherit)]
  #[error(transparent)]
  Changed(JsErrorBox),
  #[class(inherit)]
  #[error("Failed writing lockfile")]
  Io(#[source] std::io::Error),
  /// (Ende only.)
  #[class(generic)]
  #[error("Not writing '{}': {reason}", .path.display())]
  Refused { path: PathBuf, reason: String },
}

/// (Ende only.) The lock taken around a lockfile write.
#[derive(Debug, Clone)]
pub enum LockfileWriteLock {
  /// None is used (no Ende folder, e.g. in memory).
  None,
  /// The lock file (see [`crate::workspace_lock::lockfile_lock_path`]).
  Path(PathBuf),
  /// There should be one, but the Ende folder isn't known: why.
  Unavailable(String),
}

#[allow(clippy::disallowed_types, reason = "definition")]
pub type LockfileLockRc<TSys> = ende_maybe_sync::MaybeArc<LockfileLock<TSys>>;

/// (Ende only.) The lockfile as this process last read or wrote it.
#[derive(Debug, Default)]
struct LockfileBase {
  /// The file's text, or `None` if there was no file.
  text: Option<String>,
  content: LockfileContent,
}

#[derive(Debug)]
pub struct LockfileLock<TSys: LockfileSys> {
  sys: TSys,
  lockfile: Mutex<Lockfile>,
  /// (Ende only.) What a write merges this process's changes against when
  /// the file changed on disk in the meantime.
  base: Mutex<LockfileBase>,
  /// (Ende only.) The lock taken around each write (see
  /// [`crate::workspace_lock`]).
  write_lock: LockfileWriteLock,
  pub filename: PathBuf,
  frozen: bool,
  /// (Ende only.) Whether the config freezes it (`"lock": {"frozen": true}`),
  /// whatever `--frozen` says: running without the flag freezes it again.
  config_frozen: bool,
  skip_write: bool,
}

impl<TSys: LockfileSys> LockfileLock<TSys> {
  /// Get the inner ende_lockfile::Lockfile.
  pub fn lock(&self) -> Guard<'_, Lockfile> {
    Guard {
      guard: self.lockfile.lock(),
    }
  }

  /// Creates an adapter for the lockfile that can be provided to deno_graph.
  #[cfg(feature = "graph")]
  pub fn as_deno_graph_locker(&self) -> DenoGraphLocker<'_, TSys> {
    DenoGraphLocker(self)
  }

  pub fn set_workspace_config(
    &self,
    options: ende_lockfile::SetWorkspaceConfigOptions,
  ) {
    self.lockfile.lock().set_workspace_config(options);
  }

  #[cfg(feature = "graph")]
  pub fn fill_graph(&self, graph: &mut deno_graph::ModuleGraph) {
    let lockfile = self.lockfile.lock();
    graph.fill_from_lockfile(deno_graph::FillFromLockfileOptions {
      redirects: lockfile
        .content
        .redirects
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str())),
      package_specifiers: lockfile
        .content
        .packages
        .specifiers
        .iter()
        .map(|(dep, id)| (dep, id.as_str())),
    });
  }

  /// (Ende only.) Whether the lockfile is frozen (`--frozen`, or `"lock":
  /// {"frozen": true}`): changing it is an error, so nothing can be
  /// approved into it.
  pub fn is_frozen(&self) -> bool {
    self.frozen
  }

  /// (Ende only.) Whether the config freezes the lockfile (see
  /// `config_frozen`).
  pub fn is_frozen_by_config(&self) -> bool {
    self.config_frozen
  }

  pub fn overwrite(&self) -> bool {
    self.lockfile.lock().overwrite
  }

  /// (Ende only.) Sets the lock taken around each write.
  pub fn set_write_lock(&mut self, lock: LockfileWriteLock) {
    self.write_lock = lock;
  }

  pub fn write_if_changed(&self) -> Result<(), LockfileWriteError>
  where
    <TSys as sys_traits::BaseFsOpen>::File: Send,
  {
    if self.skip_write {
      return Ok(());
    }

    self
      .error_if_changed()
      .map_err(LockfileWriteError::Changed)?;
    let mut lockfile = self.lockfile.lock();
    if !lockfile.has_content_changed && !lockfile.overwrite {
      return Ok(()); // nothing to do
    }
    // If the lockfile path is a symlink, resolve it to its target so the
    // atomic write below replaces the target file rather than clobbering the
    // symlink with a freshly created regular file. This matches how the
    // ende.json/package.json writes follow symlinks (they write in place).
    let write_path = if self.sys.fs_is_symlink_no_err(&lockfile.filename) {
      self
        .sys
        .fs_canonicalize(&lockfile.filename)
        .unwrap_or_else(|_| lockfile.filename.clone())
    } else {
      lockfile.filename.clone()
    };
    // (Ende only.) Another process may have written the file since this one
    // read it. Take turns with it, and keep what it wrote: this process's
    // changes are merged into the file as it is now. The lock is held only
    // for this read, merge and write. Without the lock (a locks folder that
    // can't be written, say) the merge still happens, unprotected.
    let _write_lock = match &self.write_lock {
      LockfileWriteLock::None => None,
      LockfileWriteLock::Path(path) => {
        match crate::workspace_lock::lock_workspace(
          &self.sys,
          path.clone(),
          || {
            log::info!(
              "Waiting for another ende command to finish writing {}",
              write_path.display()
            );
          },
        ) {
          Ok(lock) => Some(lock),
          Err(err) => {
            warn_unlocked_once(&write_path, &err.to_string());
            None
          }
        }
      }
      LockfileWriteLock::Unavailable(reason) => {
        warn_unlocked_once(&write_path, reason);
        None
      }
    };
    let mut base = self.base.lock();
    // (Ende only.) For the "Created" line.
    let mut created = false;
    if !lockfile.overwrite {
      let on_disk = match self.sys.fs_read_to_string(&write_path) {
        Ok(text) => Some(text.into_owned()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(LockfileWriteError::Io(err)),
      };
      created = on_disk.is_none();
      let theirs = match &on_disk {
        Some(text) if base.text.as_deref() == Some(text.as_str()) => None,
        Some(text) => match read_on_disk(text) {
          OnDisk::Current(theirs) => Some(*theirs),
          // A format this version upgrades: replaced, as before.
          OnDisk::Older => None,
          // Only this process's own changes go back, as when deleted.
          OnDisk::Emptied => Some(LockfileContent::default()),
          OnDisk::Refuse(reason) => {
            return Err(LockfileWriteError::Refused {
              path: write_path,
              reason,
            });
          }
        },
        // Deleted since it was read: only this process's own changes go
        // back, not what it had read.
        None if base.text.is_some() => Some(LockfileContent::default()),
        None => None,
      };
      if let Some(theirs) = theirs {
        let ours = std::mem::take(&mut lockfile.content);
        match LockfileContent::merge_changes(
          &base.content,
          ours.clone(),
          theirs,
        ) {
          Ok(merged) => lockfile.content = merged,
          Err(err) => {
            lockfile.content = ours;
            return Err(LockfileWriteError::Refused {
              path: write_path,
              reason: conflict_reason(&err),
            });
          }
        }
      }
    }
    let Some(bytes) = lockfile.resolve_write_bytes() else {
      return Ok(()); // nothing to do
    };
    // do an atomic write to reduce the chance of multiple ende
    // processes corrupting the file
    const CACHE_PERM: u32 = 0o644;
    atomic_write_file_with_retries(&self.sys, &write_path, &bytes, CACHE_PERM)
      .map_err(LockfileWriteError::Io)?;
    // (Ende only.) A new file in the project is worth a line, for a person
    // watching; scripts and logs don't need it, so only on a terminal.
    if created && std::io::IsTerminal::is_terminal(&std::io::stderr()) {
      // Relative to the current folder when it's in it.
      #[allow(
        clippy::disallowed_methods,
        reason = "only to shorten a path in a message"
      )]
      let cwd = std::env::current_dir().ok();
      let shown = cwd
        .as_deref()
        .and_then(|cwd| write_path.strip_prefix(cwd).ok())
        .unwrap_or(&write_path);
      log::info!(
        "{} {}",
        deno_terminal::colors::green("Created"),
        shown.display()
      );
    }
    lockfile.has_content_changed = false;
    *base = LockfileBase {
      text: String::from_utf8(bytes).ok(),
      content: lockfile.content.clone(),
    };
    Ok(())
  }

  pub async fn discover(
    sys: TSys,
    flags: LockfileFlags,
    workspace: &Workspace,
    maybe_external_import_map: Option<&serde_json::Value>,
  ) -> Result<Option<Self>, AnyError> {
    if flags.no_lock {
      return Ok(None);
    }
    let file_path = match flags.lock {
      Some(path) => path,
      None => match workspace.resolve_lockfile_path(&sys)? {
        Some(path) => path,
        None => return Ok(None),
      },
    };
    let root_folder = workspace.root_folder_configs();
    let config_frozen = root_folder
      .ende_json
      .as_ref()
      .and_then(|c| c.to_lock_config().ok().flatten().map(|c| c.frozen()))
      .unwrap_or(false);
    let frozen = flags.frozen_lockfile.unwrap_or(config_frozen);
    let mut lockfile = Self::read_from_path(
      sys,
      LockfileReadFromPathOptions {
        file_path,
        frozen,
        skip_write: flags.skip_write,
      },
    )
    .await?;
    lockfile.config_frozen = config_frozen;
    let root_url = workspace.root_dir_url();
    let config = ende_lockfile::WorkspaceConfig {
      root: WorkspaceMemberConfig {
        // package.json is not supported in Ende
        package_json_deps: Default::default(),
        dependencies: without_npm_reqs(
          if let Some(map) = maybe_external_import_map {
            ende_config::import_map::import_map_deps_from_value(map)
              .collect::<HashSet<_>>()
          } else {
            root_folder
              .ende_json
              .as_deref()
              .map(|d| d.dependencies())
              .unwrap_or_default()
          },
        ),
      },
      members: workspace
        .config_folders()
        .iter()
        .filter(|(folder_url, _)| *folder_url != root_url)
        .filter_map(|(folder_url, folder)| {
          Some((
            {
              // should never be None here, but just ignore members that
              // do fail for this
              let mut relative_path = root_url.make_relative(folder_url)?;
              if relative_path.ends_with('/') {
                // make it slightly cleaner by removing the trailing slash
                relative_path.pop();
              }
              relative_path
            },
            {
              let config = WorkspaceMemberConfig {
                package_json_deps: Default::default(),
                dependencies: without_npm_reqs(
                  folder
                    .ende_json
                    .as_deref()
                    .map(|d| d.dependencies())
                    .unwrap_or_default(),
                ),
              };
              if config.dependencies.is_empty() {
                // exclude empty workspace members
                return None;
              }
              config
            },
          ))
        })
        .collect(),
      links: workspace
        .link_ende_jsons()
        .filter_map(|ende_json| {
          let name = ende_json.json.name.as_ref()?;
          let key = StringBuilder::<String>::build(|builder| {
            builder.append("jsr:");
            builder.append(name);
            if let Some(version) = &ende_json.json.version {
              builder.append('@');
              builder.append(version);
            }
          })
          .unwrap();
          let value = ende_lockfile::LockfileLinkContent {
            dependencies: without_npm_reqs(ende_json.dependencies()),
            optional_dependencies: Default::default(),
            peer_dependencies: Default::default(),
            peer_dependencies_meta: Default::default(),
          };
          Some((key, value))
        })
        .collect(),
      npm_overrides: None,
    };
    lockfile.set_workspace_config(ende_lockfile::SetWorkspaceConfigOptions {
      no_npm: false,
      no_config: flags.no_config,
      config,
    });
    Ok(Some(lockfile))
  }

  pub async fn read_from_path(
    sys: TSys,
    opts: LockfileReadFromPathOptions,
  ) -> Result<LockfileLock<TSys>, AnyError> {
    let mut base = LockfileBase::default();
    let lockfile = match sys.fs_read_to_string(&opts.file_path) {
      Ok(text) => {
        let mut lockfile = Lockfile::new(
          ende_lockfile::NewLockfileOptions {
            file_path: opts.file_path,
            content: &text,
            overwrite: false,
          },
          &NoNpmPackageInfoProvider,
        )
        .await
        .map_err(with_regenerate_hint)?;
        // Dropping stale npm entries is not a change by itself: the file is
        // left as is (and `--frozen` passes) until something else causes a
        // write, which then omits them.
        lockfile.content.remove_npm_entries();
        // (Ende only.)
        base = LockfileBase {
          text: Some(text.into_owned()),
          content: lockfile.content.clone(),
        };
        lockfile
      }
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
        Lockfile::new_empty(opts.file_path, false)
      }
      Err(err) => {
        return Err(err).with_context(|| {
          format!("Failed reading lockfile '{}'", opts.file_path.display())
        });
      }
    };
    Ok(LockfileLock {
      sys,
      filename: lockfile.filename.clone(),
      lockfile: Mutex::new(lockfile),
      base: Mutex::new(base),
      write_lock: LockfileWriteLock::None,
      frozen: opts.frozen,
      config_frozen: false,
      skip_write: opts.skip_write,
    })
  }

  pub fn error_if_changed(&self) -> Result<(), JsErrorBox> {
    if !self.frozen {
      return Ok(());
    }
    let lockfile = self.lockfile.lock();
    if lockfile.has_content_changed {
      let contents = match self.sys.fs_read_to_string(&lockfile.filename) {
        Ok(contents) => contents,
        // (Ende only.) Not out of date: missing, and required. The same
        // command unfrozen records all it imports, with all its flags
        // (`--frozen=false` overrides lock.frozen too); `ende ci` can't
        // run unfrozen, and plain `ende install` records what it does, unless
        // lock.frozen freezes it too.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
          let name = lockfile
            .filename
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| lockfile.filename.display().to_string());
          let unfrozen = if self.config_frozen {
            " --frozen=false"
          } else {
            ""
          };
          return Err(JsErrorBox::generic(format!(
            "{name} doesn't exist, and a frozen lockfile (`ende ci`, --frozen, or lock.frozen in ende.json) requires one. Rerun this command with --frozen=false to create it (for `ende ci`, run `ende install{unfrozen}`), then commit it."
          )));
        }
        Err(_) => Default::default(),
      };
      let new_contents = lockfile.as_json_string();
      let diff = crate::display::diff(&contents, &new_contents);
      // has an extra newline at the end
      let diff = diff.trim_end();
      const MAX_DIFF_LINES: usize = 50;
      let truncated_diff = {
        let lines: Vec<&str> = diff.lines().collect();
        if lines.len() > MAX_DIFF_LINES {
          let shown: String = lines[..MAX_DIFF_LINES].join("\n");
          let remaining = lines.len() - MAX_DIFF_LINES;
          format!("{shown}\n... {remaining} more lines omitted ...")
        } else {
          diff.to_string()
        }
      };
      // (Ende only.) The fix comes last, after the diff, where it's seen.
      Err(JsErrorBox::generic(format!(
        "The lockfile is out of date.\nchanges:\n{truncated_diff}\nRun `ende install --frozen=false`, or rerun with `--frozen=false`, to update it."
      )))
    } else {
      Ok(())
    }
  }
}

/// An adapter to use the lockfile with `deno_graph`.
#[cfg(feature = "graph")]
pub struct DenoGraphLocker<'a, TSys: LockfileSys>(&'a LockfileLock<TSys>);

#[cfg(feature = "graph")]
impl<TSys: LockfileSys> deno_graph::source::Locker
  for DenoGraphLocker<'_, TSys>
{
  fn get_remote_checksum(
    &self,
    specifier: &url::Url,
  ) -> Option<deno_graph::source::LoaderChecksum> {
    self
      .0
      .lock()
      .remote()
      .get(specifier.as_str())
      .map(|s| deno_graph::source::LoaderChecksum::new(s.clone()))
  }

  fn has_remote_checksum(&self, specifier: &url::Url) -> bool {
    self.0.lock().remote().contains_key(specifier.as_str())
  }

  fn set_remote_checksum(
    &mut self,
    specifier: &url::Url,
    checksum: deno_graph::source::LoaderChecksum,
  ) {
    self
      .0
      .lock()
      .insert_remote(specifier.to_string(), checksum.into_string())
  }

  fn get_pkg_manifest_checksum(
    &self,
    package_nv: &PackageNv,
  ) -> Option<deno_graph::source::LoaderChecksum> {
    self
      .0
      .lock()
      .content
      .packages
      .jsr
      .get(package_nv)
      .map(|s| deno_graph::source::LoaderChecksum::new(s.integrity.clone()))
  }

  fn set_pkg_manifest_checksum(
    &mut self,
    package_nv: &PackageNv,
    checksum: deno_graph::source::LoaderChecksum,
  ) {
    // a value would only exist in here if two workers raced
    // to insert the same package manifest checksum
    self
      .0
      .lock()
      .insert_package(package_nv.clone(), checksum.into_string());
  }
}

/// (Ende only.) What a lockfile write found on disk.
enum OnDisk {
  /// Written by this version (v5), read the way
  /// [`LockfileLock::read_from_path`] reads it.
  Current(Box<LockfileContent>),
  /// An older format, which this version upgrades.
  Older,
  /// No version at all (`{}`, say): treated as deleted.
  Emptied,
  /// Something this version mustn't overwrite, and why.
  Refuse(String),
}

/// (Ende only.) A lockfile that can't be read as one says how to get a
/// working one back.
fn with_regenerate_hint(err: Box<ende_lockfile::LockfileError>) -> AnyError {
  use ende_lockfile::LockfileErrorReason;
  match &err.source {
    LockfileErrorReason::Empty
    | LockfileErrorReason::ParseError(_)
    | LockfileErrorReason::DeserializationError(_)
    | LockfileErrorReason::TransformError(_) => {
      let mut message = err.to_string();
      let mut source = std::error::Error::source(err.as_ref());
      while let Some(cause) = source {
        message.push_str(&format!(": {cause}"));
        source = cause.source();
      }
      anyhow::anyhow!(
        "{message}\n  {} Restore it from version control, or delete it and run `ende install` to write a new one (extension and isolate approvals are then asked for again).",
        deno_terminal::colors::cyan("hint:"),
      )
    }
    LockfileErrorReason::UnsupportedVersion { .. } => err.into(),
  }
}

fn read_on_disk(text: &str) -> OnDisk {
  /// The sections of a v5 lockfile.
  const KNOWN: &[&str] = &[
    "version",
    "specifiers",
    "jsr",
    "npm",
    "redirects",
    "remote",
    "workspace",
    "extensions",
    "isolate",
  ];
  let value = match serde_json::from_str::<serde_json::Value>(text) {
    Ok(serde_json::Value::Object(map)) => map,
    _ => {
      return OnDisk::Refuse(
        "it changed on disk and isn't valid. Fix or remove it, then run again"
          .into(),
      );
    }
  };
  match value.get("version") {
    // Emptied (`{}`, or anything without a version): as good as deleted.
    None => return OnDisk::Emptied,
    Some(serde_json::Value::String(version))
      if matches!(version.as_str(), "1" | "2" | "3" | "4") =>
    {
      return OnDisk::Older;
    }
    Some(serde_json::Value::String(version)) if version == "5" => {}
    Some(serde_json::Value::String(version)) => {
      return OnDisk::Refuse(format!(
        "a newer version of Ende wrote it (lockfile version {version}), and this version can't merge into it. Upgrade Ende"
      ));
    }
    // Every version is a string.
    Some(_) => {
      return OnDisk::Refuse(
        "it changed on disk and isn't valid. Fix or remove it, then run again"
          .into(),
      );
    }
  }
  let unknown = value
    .keys()
    .filter(|key| !KNOWN.contains(&key.as_str()))
    .map(|key| key.as_str())
    .collect::<Vec<_>>();
  if !unknown.is_empty() {
    return OnDisk::Refuse(format!(
      "it has sections this version of Ende doesn't know ({}), so a newer version of Ende probably wrote it. Upgrade Ende",
      unknown.join(", ")
    ));
  }
  match LockfileContent::from_json(serde_json::Value::Object(value)) {
    Ok(mut content) => {
      content.remove_npm_entries();
      OnDisk::Current(Box::new(content))
    }
    Err(err) => OnDisk::Refuse(format!(
      "it changed on disk and can't be read ({err}). Fix or remove it, then run again"
    )),
  }
}

/// (Ende only.) Why a merge conflict refuses the write, and what to do.
fn conflict_reason(err: &ende_lockfile::MergeConflictError) -> String {
  match err.kind {
    ende_lockfile::MergeConflictKind::Integrity => {
      let key = crate::display::redacted_url_text(&err.key);
      format!(
        "another ende command recorded a different checksum for {key} than this one. Run the command again. If it keeps happening, the server is sending different content for {key}"
      )
    }
    ende_lockfile::MergeConflictKind::Approval => format!(
      "approvals for {} changed in another ende command while this one ran. Run the command again",
      err.key
    ),
  }
}

/// (Ende only.) Says, once per process, that a lockfile write goes ahead
/// without its lock.
fn warn_unlocked_once(lockfile: &std::path::Path, reason: &str) {
  static WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
  if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
    log::warn!(
      "{} {reason}. Writing {} without the lock, so a command running at the same time could undo this change. Set ENDE_DIR to a folder you can write to.",
      deno_terminal::colors::yellow("Warning"),
      lockfile.display()
    );
  }
}

/// npm packages aren't supported, so npm requirements never go in the
/// lockfile.
fn without_npm_reqs(
  reqs: HashSet<deno_semver::jsr::JsrDepPackageReq>,
) -> HashSet<deno_semver::jsr::JsrDepPackageReq> {
  reqs
    .into_iter()
    .filter(|req| req.kind != deno_semver::package::PackageKind::Npm)
    .collect()
}

#[cfg(test)]
mod test {
  use super::*;

  // (Ende only.) A conflict message names the key without secrets, and
  // doesn't say to remove the lockfile.
  #[test]
  fn conflict_reasons_redact_and_say_to_run_again() {
    let reason = conflict_reason(&ende_lockfile::MergeConflictError {
      kind: ende_lockfile::MergeConflictKind::Integrity,
      key: "https://u:p@x.test/mod.ts?token=s3cr3t".to_string(),
    });
    assert!(reason.contains("https://x.test/mod.ts"), "{reason}");
    assert!(!reason.contains("s3cr3t") && !reason.contains("u:p"));
    assert!(reason.contains("Run the command again"), "{reason}");
    assert!(!reason.contains("remove"), "{reason}");
    let reason = conflict_reason(&ende_lockfile::MergeConflictError {
      kind: ende_lockfile::MergeConflictKind::Approval,
      key: "K2".to_string(),
    });
    assert_eq!(
      reason,
      "approvals for K2 changed in another ende command while this one ran. Run the command again"
    );
  }

  // (Ende only.) What a write does with what it finds on disk.
  #[test]
  fn read_on_disk_kinds() {
    assert!(matches!(read_on_disk("{}"), OnDisk::Emptied));
    assert!(matches!(
      read_on_disk(r#"{ "remote": {} }"#),
      OnDisk::Emptied
    ));
    assert!(matches!(
      read_on_disk(r#"{ "version": "4" }"#),
      OnDisk::Older
    ));
    assert!(matches!(
      read_on_disk(r#"{ "version": "5" }"#),
      OnDisk::Current(_)
    ));
    let OnDisk::Refuse(reason) = read_on_disk(r#"{ "version": "6" }"#) else {
      panic!();
    };
    assert!(
      reason.contains("newer version of Ende wrote it (lockfile version 6)")
    );
    assert!(!reason.contains("remove"));
    for invalid in ["{ nope", r#"{ "version": 5 }"#] {
      let OnDisk::Refuse(reason) = read_on_disk(invalid) else {
        panic!("{invalid}");
      };
      assert!(reason.contains("Fix or remove it"), "{invalid}: {reason}");
    }
  }
}
