// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::fmt::Debug;
use std::hash::Hash;
use std::io::Write;
use std::net::IpAddr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::Path;
use std::path::PathBuf;
use std::string::ToString;
use std::sync::Arc;
use std::sync::OnceLock;

use capacity_builder::StringBuilder;
use deno_path_util::normalize_path;
use deno_path_util::url_to_file_path;
use deno_terminal::colors;
use deno_unsync::sync::AtomicFlag;
use fqdn::FQDN;
use ipnet::IpNet;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::de;
use url::Url;

pub mod broker;
mod ipc_pipe;
pub mod prompter;
mod runtime_descriptor_parser;
pub mod which;

use prompter::MAYBE_CURRENT_STACKTRACE;
use prompter::permission_prompt;
pub use runtime_descriptor_parser::RuntimePermissionDescriptorParser;

use self::prompter::PromptResponse;
use self::which::WhichSys;

#[derive(Debug, Eq, PartialEq)]
pub enum BrokerResponse {
  Allow,
  Deny { message: Option<String> },
}

use self::broker::has_broker;
use self::broker::maybe_check_with_broker;

/// What a permission check does with the permission broker's answer.
#[derive(Debug, PartialEq, Eq)]
enum BrokerDecision {
  Allow,
  Deny {
    message: Option<String>,
  },
  /// No broker, or its answer doesn't settle it: the permission's own
  /// state decides.
  OwnState,
}

/// On an extension's thread (`extension:@scope/name`) or a sandbox's
/// (`isolate` in ende.json) the broker can only narrow: its "allow" still
/// needs the thread's own permissions (the app's grant ∩ the extension's
/// manifest, or a sandbox's grant ∩ the app's) to grant the request, because
/// the broker can't tell those requests from the app's.
fn broker_decision(
  response: Option<BrokerResponse>,
  on_labelled_thread: bool,
) -> BrokerDecision {
  match response {
    None => BrokerDecision::OwnState,
    Some(BrokerResponse::Allow) if on_labelled_thread => {
      BrokerDecision::OwnState
    }
    Some(BrokerResponse::Allow) => BrokerDecision::Allow,
    Some(BrokerResponse::Deny { message }) => BrokerDecision::Deny { message },
  }
}

pub type OtelAuditFn =
  fn(permission: &str, value: &str, stack: Option<&[String]>);

pub enum AuditSink {
  File(Mutex<std::fs::File>),
  Otel(OtelAuditFn),
}

pub static AUDIT_SINK: OnceLock<AuditSink> = OnceLock::new();

#[derive(Debug, thiserror::Error, deno_error::JsError)]
#[error("{}", custom_message.as_ref().cloned().unwrap_or_else(|| denied_message(access, name, *state)))]
#[class("NotCapable")]
pub struct PermissionDeniedError {
  pub access: String,
  pub name: &'static str,
  pub custom_message: Option<String>,
  pub state: PermissionState,
}

fn denied_message(
  access: &str,
  name: &'static str,
  state: PermissionState,
) -> String {
  let message = labelled_or_app_denied_message(access, name, state);
  // (Ende only.) Say so when no grant of this thread's could follow the
  // path (see [`walk_grant`]).
  match current_thread_label()
    .and_then(|_| quoted(access))
    .and_then(climbing_link_note)
  {
    Some(note) => format!("{message}. {note}"),
    None => message,
  }
}

thread_local! {
  /// (Ende only.) The grants, as written, that this thread's checks found
  /// following a symlink that climbs with `..` (see [`walk_grant`]),
  /// for a denial to say why.
  static CLIMBING_GRANTS: std::cell::RefCell<Vec<PathBuf>> =
    const { std::cell::RefCell::new(Vec::new()) };
}

/// Why an extension's or a sandbox's grant holding `path` as written gives
/// nothing: it follows a symlink whose target climbs with `..` (see
/// [`walk_grant`]). Only words an error message.
fn climbing_link_note(path: &str) -> Option<String> {
  #[allow(clippy::disallowed_methods, reason = "only words an error message")]
  let path = std::env::current_dir().ok()?.join(path);
  CLIMBING_GRANTS.with(|grants| {
    grants.borrow().iter().find_map(|grant| {
      if !path.starts_with(grant) {
        return None;
      }
      Some(match walk_grant(grant) {
        GrantWalk::Leads { .. } => return None,
        GrantWalk::Unreadable(link) => format!(
          "Its grant \"{}\" leads through \"{}\", a link whose target can't be read, so no sandbox or extension may use it",
          grant.display(),
          link.display()
        ),
        GrantWalk::Climbs(Some((link, target))) => format!(
          "Its grant \"{}\" leads through \"{}\", a symlink whose target \"{}\" climbs with \"..\", and no sandbox or extension may use a grant that follows such a link",
          grant.display(),
          link.display(),
          target.display()
        ),
        GrantWalk::Climbs(None) => format!(
          "Its grant \"{}\" follows more than 40 symlinks, so no sandbox or extension may use it",
          grant.display()
        ),
      })
    })
  })
}

/// [`denied_message`] without what it adds.
fn labelled_or_app_denied_message(
  access: &str,
  name: &'static str,
  state: PermissionState,
) -> String {
  if let Some(rule) = current_sandbox_label() {
    return sandbox_denied_message(&rule, access, name, state);
  }
  match current_extension_label() {
    // (Ende only.) Denied outright: say why when the grant shows it.
    Some(label)
      if matches!(
        state,
        PermissionState::Denied | PermissionState::DeniedPartial
      ) =>
    {
      match extension_denial(&label, access, name) {
        Some(ExtensionDenial::DenyEntry) => format!(
          "{label}: Requires {access}, which ende.json denies to this extension (a \"deny\" entry in extensions[\"{label}\"].permissions.{name})"
        ),
        Some(ExtensionDenial::RunPath) => format!(
          "{label}: Requires {access}, which ende.json lets this extension run (extensions[\"{label}\"].permissions.run), so it can't write it"
        ),
        None => format!(
          "{label}: Requires {access}, which is denied to this extension"
        ),
      }
    }
    Some(label) => format!(
      "{label}: Requires {access}. Grant it in ende.json under extensions[\"{label}\"].permissions.{name} (the extension's manifest must ask for it too)"
    ),
    None => match (name == "write")
      .then(|| extension_owning_path(access))
      .flatten()
    {
      Some(label) => format!(
        "Requires {access}, which is in the directory of extension \"{label}\" declared in ende.json. An extension's source can't change while the app runs"
      ),
      None => match (name == "write")
        .then(|| path_owner(access, &EXTENSION_PINNED_PATHS))
        .flatten()
      {
        Some(reason) => format!("Requires {access}, which {reason}"),
        // (Ende only.) A strict check (rename, recursive remove) of a folder
        // that holds a denied path: a flag wouldn't help.
        None if state == PermissionState::DeniedPartial => format!(
          "Requires {access} and everything inside it, but a path inside it is denied"
        ),
        None => {
          format!("Requires {access}, {}", format_permission_error(name))
        }
      },
    },
  }
}

/// The directories of the local extensions an app declares, which the app
/// may not write to (see `set_extension_directories`).
static EXTENSION_DIRECTORIES: std::sync::RwLock<Vec<(PathBuf, String)>> =
  std::sync::RwLock::new(Vec::new());

/// Records the directories of the local extensions the app declares, with
/// the extension names, so a write denied there names the extension. The
/// denial itself comes from `deny_write` entries for the same directories.
pub fn set_extension_directories(directories: Vec<(PathBuf, String)>) {
  if let Ok(mut current) = EXTENSION_DIRECTORIES.write() {
    *current = directories;
  }
}

/// The files and folders that declare and pin an app's extensions (its
/// config file, its lockfile, its vendor folder), which the app may not write
/// to while it declares extensions, each with why. Only used to word the
/// denial; the denial itself comes from `deny_write` entries.
static EXTENSION_PINNED_PATHS: std::sync::RwLock<Vec<(PathBuf, String)>> =
  std::sync::RwLock::new(Vec::new());

/// Records the paths that declare and pin the app's extensions, with the
/// reason a write there is denied (e.g. "pins this app's extensions").
pub fn set_extension_pinned_paths(paths: Vec<(PathBuf, String)>) {
  if let Ok(mut current) = EXTENSION_PINNED_PATHS.write() {
    *current = paths;
  }
}

/// (Ende only.) Each extension's grant, by extension name, so a denial on
/// its thread can say what denied it. Only used to word the message.
static EXTENSION_GRANTS: std::sync::RwLock<Vec<(String, PermissionsOptions)>> =
  std::sync::RwLock::new(Vec::new());

/// (Ende only.) Records the grant extension `label` runs with (see
/// [`EXTENSION_GRANTS`]).
pub fn set_extension_grant(label: &str, options: &PermissionsOptions) {
  if let Ok(mut grants) = EXTENSION_GRANTS.write() {
    grants.retain(|(other, _)| other != label);
    grants.push((label.to_string(), options.clone()));
  }
}

/// (Ende only.) What in an extension's grant denies an access.
enum ExtensionDenial {
  /// A `deny` entry covers it.
  DenyEntry,
  /// A write to a file the grant lets it run (allowed `run` paths are
  /// write-denied).
  RunPath,
}

/// (Ende only.) What in the grant of extension `label` denies the `name`
/// access quoted in `access`, if the grant shows it. A broker's denial, say,
/// shows in no grant.
fn extension_denial(
  label: &str,
  access: &str,
  name: &str,
) -> Option<ExtensionDenial> {
  let grants = EXTENSION_GRANTS.read().ok()?;
  let options = &grants.iter().find(|(other, _)| other == label)?.1;
  let value = quoted(access)?;
  let is_path = matches!(name, "read" | "write" | "ffi");
  let covers = |entry: &str| {
    if is_path {
      match (real_path(value), real_path(entry)) {
        (Some(path), Some(entry)) => path.starts_with(entry),
        _ => false,
      }
    } else {
      // A host entry covers each of its ports.
      value == entry || value.starts_with(&format!("{entry}:"))
    }
  };
  let deny = match name {
    "read" => &options.deny_read,
    "write" => &options.deny_write,
    "ffi" => &options.deny_ffi,
    "net" => &options.deny_net,
    "env" => &options.deny_env,
    "run" => &options.deny_run,
    "sys" => &options.deny_sys,
    "import" => &options.deny_import,
    _ => &None,
  };
  // An empty list denies it all.
  if let Some(deny) = deny
    && (deny.is_empty() || deny.iter().any(|entry| covers(entry)))
  {
    return Some(ExtensionDenial::DenyEntry);
  }
  // A command name is found on the PATH; only paths are compared.
  let path = real_path(value)?;
  if name == "write"
    && options.allow_run.iter().flatten().any(|entry| {
      entry.contains(['/', std::path::MAIN_SEPARATOR])
        && real_path(entry).is_some_and(|run| run == path)
    })
  {
    return Some(ExtensionDenial::RunPath);
  }
  None
}

/// The extension whose directory holds the path quoted in `access`
/// (`write access to "<path>"`), if any. Only used to word the message.
fn extension_owning_path(access: &str) -> Option<String> {
  path_owner(access, &EXTENSION_DIRECTORIES)
}

/// The text quoted in `access` (`write access to "<path>"`).
fn quoted(access: &str) -> Option<&str> {
  let start = access.find('"')?;
  let end = access.rfind('"')?;
  access.get(start + 1..end)
}

/// `path` made absolute against the current directory, with symlinks
/// resolved in its nearest existing ancestor (it may not exist yet). Only
/// used to word messages.
fn real_path(path: &str) -> Option<PathBuf> {
  let path = PathBuf::from(path);
  #[allow(clippy::disallowed_methods, reason = "only words an error message")]
  let path = if path.is_absolute() {
    path
  } else {
    std::env::current_dir().ok()?.join(path)
  };
  let mut existing = path.as_path();
  let mut rest = Vec::new();
  #[allow(clippy::disallowed_methods, reason = "only words an error message")]
  let real = loop {
    if let Ok(real) = std::fs::canonicalize(existing) {
      break rest
        .iter()
        .rev()
        .fold(real, |path: PathBuf, part| path.join(part));
    }
    rest.push(existing.file_name()?.to_os_string());
    existing = existing.parent()?;
  };
  Some(real)
}

/// The label of the first entry in `owners` whose path holds the path quoted
/// in `access` (`write access to "<path>"`), with symlinks resolved.
fn path_owner(
  access: &str,
  owners: &std::sync::RwLock<Vec<(PathBuf, String)>>,
) -> Option<String> {
  let directories = owners.read().ok()?;
  if directories.is_empty() {
    return None;
  }
  let real = real_path(quoted(access)?)?;
  directories
    .iter()
    .find(|(dir, _)| real.starts_with(dir))
    .map(|(_, label)| label.clone())
}

fn format_permission_error(name: &'static str) -> String {
  permission_flag_hint(name, standalone_subcommand())
}

/// What runs on a thread that isn't the app's own: an extension's worker or
/// a sandbox's. See [`set_thread_extension_label`] and
/// [`set_thread_sandbox_label`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadLabel {
  /// The extension (`extension:@scope/name`) whose worker runs here.
  Extension(String),
  /// The `isolate` rule (its matcher as written in ende.json) whose sandbox
  /// runs here.
  Sandbox(String),
}

thread_local! {
  /// What runs on this thread, if it isn't the app: permission errors raised
  /// here name it and point at its grant in ende.json instead of at a
  /// command-line flag, and the broker can only narrow here.
  static THREAD_LABEL: std::cell::RefCell<Option<ThreadLabel>> =
    const { std::cell::RefCell::new(None) };
  /// Set while a sandbox's check consults the app's container (see
  /// [`PermissionsContainer::chained_to`]).
  static IN_APP_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the current thread as running the worker of extension `label`, so
/// permission errors raised on it name the extension. Set once, when the
/// extension's worker thread starts.
pub fn set_thread_extension_label(label: Option<String>) {
  set_thread_label(label.map(ThreadLabel::Extension));
}

/// Marks the current thread as running the sandbox of `isolate` rule `rule`:
/// permission errors raised on it name the rule, it never prompts, and the
/// broker can only narrow. Set once, when the sandbox's worker thread starts.
pub fn set_thread_sandbox_label(rule: Option<String>) {
  set_thread_label(rule.map(ThreadLabel::Sandbox));
}

/// Sets what runs on the current thread. A worker started from a labelled
/// thread gets the same label (see [`current_thread_label`]).
pub fn set_thread_label(label: Option<ThreadLabel>) {
  THREAD_LABEL.with(|cell| *cell.borrow_mut() = label);
}

/// What runs on the current thread, if it isn't the app.
pub fn current_thread_label() -> Option<ThreadLabel> {
  THREAD_LABEL.with(|cell| cell.borrow().clone())
}

fn current_extension_label() -> Option<String> {
  match current_thread_label() {
    Some(ThreadLabel::Extension(label)) => Some(label),
    _ => None,
  }
}

fn current_sandbox_label() -> Option<String> {
  match current_thread_label() {
    Some(ThreadLabel::Sandbox(rule)) => Some(rule),
    _ => None,
  }
}

fn in_app_check() -> bool {
  IN_APP_CHECK.with(|cell| cell.get())
}

/// `isolate["…"]` or `extension:…`.
impl std::fmt::Display for ThreadLabel {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::Extension(name) => write!(f, "extension:{name}"),
      Self::Sandbox(rule) => write!(f, "isolate[\"{rule}\"]"),
    }
  }
}

impl ThreadLabel {
  /// How denials name it: the extension's name or the rule's matcher.
  fn name(&self) -> &str {
    match self {
      Self::Extension(name) | Self::Sandbox(name) => name,
    }
  }
}

/// What no labelled thread (an extension's or a sandbox's) may write, even
/// when its grant allows it, and where code may be loaded from. Set once by
/// the CLI before workers start (see [`set_labelled_write_guard`]).
#[derive(Clone, Debug, Default)]
pub struct LabelledWriteGuard {
  /// The config files, lockfiles and other files that configure the app
  /// (the ones in use and the names Ende looks for in the folders it looks
  /// in), with symlinks resolved. Besides these, no file whose name folds to
  /// a config or lockfile name may be written anywhere (see
  /// [`is_config_name`]).
  pub config_files: Vec<PathBuf>,
  /// The folders that are each label's own, with symlinks resolved. No
  /// other label may write there.
  pub own_folders: Vec<(ThreadLabel, Vec<PathBuf>)>,
  /// What no label may write in, whatever its grant says (no allow entry
  /// overrides these): the vendor folder, `node_modules` folders, the module
  /// cache, and the config, lockfile and import map in use.
  pub protected: Vec<PathBuf>,
  /// What each label's scoped write grant covers: the path as granted
  /// (absolute) and where it resolved at start. No code is loaded from
  /// there (see [`check_code_load`]), except by that label from its own
  /// folder.
  pub writable: Vec<(ThreadLabel, PathBuf, PathBuf)>,
}

/// A path's components as a case-folding file system compares them (see
/// [`folded_file_name`]).
type FoldedPath = Vec<String>;

fn fold_path(path: &Path) -> FoldedPath {
  path
    .components()
    .map(|component| match component {
      std::path::Component::Normal(name) => folded_file_name(name),
      other => other.as_os_str().to_string_lossy().into_owned(),
    })
    .collect()
}

fn folded_within(path: &FoldedPath, base: &FoldedPath) -> bool {
  path.len() >= base.len() && path[..base.len()] == base[..]
}

/// A path the guard compares against, prepared once: as given and where it
/// resolved when the guard was set, both folded.
#[derive(Debug)]
struct GuardPath {
  shown: PathBuf,
  forms: Vec<FoldedPath>,
}

impl GuardPath {
  fn new(path: &Path) -> Self {
    let mut forms = vec![fold_path(path)];
    if let Some(real) = resolve_write_path(path) {
      let real = fold_path(&real);
      if !forms.contains(&real) {
        forms.push(real);
      }
    }
    Self {
      shown: path.to_path_buf(),
      forms,
    }
  }

  fn holds(&self, forms: &[FoldedPath]) -> bool {
    self
      .forms
      .iter()
      .any(|base| forms.iter().any(|path| folded_within(path, base)))
  }
}

/// [`LabelledWriteGuard`] with every path folded and resolved once, so a
/// check only resolves the path being written or loaded.
#[derive(Debug, Default)]
struct PreparedGuard {
  config_files: Vec<GuardPath>,
  protected: Vec<GuardPath>,
  own_folders: Vec<(ThreadLabel, Vec<GuardPath>)>,
  /// Each grant's owner, its path as written, and its forms at start.
  writable: Vec<(ThreadLabel, PathBuf, GuardPath)>,
}

static LABELLED_WRITE_GUARD: std::sync::RwLock<
  Option<std::sync::Arc<PreparedGuard>>,
> = std::sync::RwLock::new(None);

fn prepared_guard() -> Option<std::sync::Arc<PreparedGuard>> {
  read_prepared_guard(&LABELLED_WRITE_GUARD)
}

type GuardLock = std::sync::RwLock<Option<std::sync::Arc<PreparedGuard>>>;

fn read_prepared_guard(
  lock: &GuardLock,
) -> Option<std::sync::Arc<PreparedGuard>> {
  // A poisoned lock still holds the guard; an empty one would fence nothing.
  lock
    .read()
    .unwrap_or_else(std::sync::PoisonError::into_inner)
    .clone()
}

/// Sets what labelled threads may never write (see [`LabelledWriteGuard`]).
pub fn set_labelled_write_guard(guard: LabelledWriteGuard) {
  let prepared = prepare_guard(&guard);
  *LABELLED_WRITE_GUARD
    .write()
    .unwrap_or_else(std::sync::PoisonError::into_inner) =
    Some(std::sync::Arc::new(prepared));
  *LIVE_GRANTS
    .lock()
    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
  GRANT_TARGETS
    .lock()
    .unwrap_or_else(std::sync::PoisonError::into_inner)
    .clear();
}

fn prepare_guard(guard: &LabelledWriteGuard) -> PreparedGuard {
  PreparedGuard {
    config_files: guard
      .config_files
      .iter()
      .map(|p| GuardPath::new(p))
      .collect(),
    protected: guard.protected.iter().map(|p| GuardPath::new(p)).collect(),
    own_folders: guard
      .own_folders
      .iter()
      .map(|(label, folders)| {
        (
          label.clone(),
          folders.iter().map(|p| GuardPath::new(p)).collect(),
        )
      })
      .collect(),
    writable: guard
      .writable
      .iter()
      .map(|(label, granted, at_start)| {
        let mut path = GuardPath::new(granted);
        let at_start = fold_path(at_start);
        if !path.forms.contains(&at_start) {
          path.forms.push(at_start);
        }
        (label.clone(), granted.clone(), path)
      })
      .collect(),
  }
}

/// Bumped on every write a labelled thread asks for: it may re-point a
/// grant's folder, so the fence resolves grants again (see
/// [`live_grant_forms`]).
static LABELLED_WRITES: std::sync::atomic::AtomicU64 =
  std::sync::atomic::AtomicU64::new(0);

/// Where each grant resolves now, cached for one burst of loads: reused
/// only while no labelled thread asked to write and for at most
/// [`LIVE_GRANTS_TTL`].
static LIVE_GRANTS: std::sync::Mutex<Option<LiveGrants>> =
  std::sync::Mutex::new(None);

/// When the grants were resolved, how many labelled writes had been asked
/// for then, and where each grant resolved.
type LiveGrants = (std::time::Instant, u64, Vec<Option<FoldedPath>>);

const LIVE_GRANTS_TTL: std::time::Duration =
  std::time::Duration::from_millis(50);

/// Every real folder a grant resolved to when a labelled thread wrote
/// through it: grow-only, so code written there stays fenced even after the
/// grant's symlink is re-pointed again (by the app too).
static GRANT_TARGETS: std::sync::Mutex<Vec<(usize, FoldedPath)>> =
  std::sync::Mutex::new(Vec::new());

/// Records where each grant holding `written` (a path a labelled thread
/// writes, as written and made absolute) resolves now.
fn record_grant_targets(guard: &PreparedGuard, written: &FoldedPath) {
  for (index, (_, granted, grant)) in guard.writable.iter().enumerate() {
    if !folded_within(written, &grant.forms[0]) {
      continue;
    }
    let Some(now) = resolve_write_path(granted).map(|p| fold_path(&p)) else {
      continue;
    };
    let mut targets = match GRANT_TARGETS.lock() {
      Ok(targets) => targets,
      Err(poisoned) => poisoned.into_inner(),
    };
    if !targets
      .iter()
      .any(|(i, target)| *i == index && *target == now)
    {
      targets.push((index, now));
    }
  }
}

fn live_grant_forms(guard: &PreparedGuard) -> Vec<Option<FoldedPath>> {
  let writes = LABELLED_WRITES.load(std::sync::atomic::Ordering::SeqCst);
  let mut live = match LIVE_GRANTS.lock() {
    Ok(live) => live,
    Err(poisoned) => poisoned.into_inner(),
  };
  if let Some((at, seen, forms)) = live.as_ref()
    && *seen == writes
    && at.elapsed() < LIVE_GRANTS_TTL
  {
    return forms.clone();
  }
  let forms = guard
    .writable
    .iter()
    .map(|(_, granted, _)| resolve_write_path(granted).map(|p| fold_path(&p)))
    .collect::<Vec<_>>();
  *live = Some((std::time::Instant::now(), writes, forms.clone()));
  forms
}

/// The names of the config files and lockfiles Ende looks for.
const CONFIG_NAMES: [&str; 7] = [
  "ende.json",
  "ende.jsonc",
  "deno.json",
  "deno.jsonc",
  "ende.lock",
  "deno.lock",
  // read beside each member's ende.json for its compiler options
  "tsconfig.json",
];

/// A file name as a file system may see it: without what Windows ignores
/// (an alternate data stream after `:`, trailing dots and spaces), case
/// folded and decomposed (APFS and NTFS fold case; APFS folds `ſ` to `s`).
fn folded_file_name(name: &std::ffi::OsStr) -> String {
  use unicode_normalization::UnicodeNormalization;
  let name = name.to_string_lossy();
  let name = name.split(':').next().unwrap_or_default();
  let name = name.trim_end_matches(['.', ' ']);
  let decomposed: String = name.nfkd().collect();
  decomposed.to_uppercase().to_lowercase().nfkd().collect()
}

/// Whether `path`'s file name is, as a file system may see it, the name of
/// a config file or lockfile Ende looks for.
fn is_config_name(path: &Path) -> bool {
  path
    .file_name()
    .map(folded_file_name)
    .is_some_and(|name| CONFIG_NAMES.contains(&name.as_str()))
}

/// `path` made absolute against the current directory, normalized, with
/// symlinks resolved in the part of it that exists.
#[allow(clippy::disallowed_methods, reason = "resolving where a path lands")]
fn resolve_write_path(path: &Path) -> Option<PathBuf> {
  let path = if path.is_absolute() {
    path.to_path_buf()
  } else {
    std::env::current_dir().ok()?.join(path)
  };
  let path = normalize_path(Cow::Owned(path)).into_owned();
  let mut existing = path.as_path();
  let mut rest = Vec::new();
  loop {
    if let Ok(real) = std::fs::canonicalize(existing) {
      return Some(
        rest
          .iter()
          .rev()
          .fold(real, |path: PathBuf, part| path.join(part)),
      );
    }
    rest.push(existing.file_name()?.to_os_string());
    existing = existing.parent()?;
  }
}

/// The extensions of the files Ende could load as code, as a file system
/// may see a name (see [`folded_file_name`]): the media types the module
/// loader runs or imports (JavaScript and TypeScript in every flavour,
/// declaration files among them, JSON and JSONC, Wasm), and native
/// libraries `Ende.dlopen` loads (`.dylib`, `.so`, versioned `.so.1.2`,
/// `.dll`, `.node`). CSS, JSON5, Markdown and source maps the module loader
/// refuses as modules, so they are data.
const CODE_EXTENSIONS: [&str; 15] = [
  "ts", "mts", "cts", "tsx", "js", "jsx", "mjs", "cjs", "json", "jsonc",
  "wasm", "dylib", "so", "dll", "node",
];

/// Whether `path`'s file name is, as a file system may see it (case folded,
/// without what Windows ignores), that of a file Ende could load as code.
/// Rule B's scan of a granted folder and the labelled write guard use the
/// same list. (Ende only.)
pub fn is_code_file_name(path: &Path) -> bool {
  let Some(name) = path.file_name().map(folded_file_name) else {
    return false;
  };
  if name
    .rsplit_once('.')
    .is_some_and(|(_, extension)| CODE_EXTENSIONS.contains(&extension))
  {
    return true;
  }
  // A versioned shared library: `libx.so.1`, `libx.so.1.2.3`.
  let parts = name.split('.').collect::<Vec<_>>();
  parts
    .iter()
    .rposition(|part| *part == "so")
    .is_some_and(|at| {
      at > 0
        && at + 1 < parts.len()
        && parts[at + 1..].iter().all(|part| {
          !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())
        })
    })
}

/// Whether every one of `forms` (a path's folded forms) is inside one of
/// `label`'s own folders.
fn within_own_folder(
  guard: &PreparedGuard,
  label: &ThreadLabel,
  forms: &[FoldedPath],
) -> bool {
  !forms.is_empty()
    && guard
      .own_folders
      .iter()
      .filter(|(owner, _)| owner == label)
      .flat_map(|(_, folders)| folders)
      .any(|own| {
        forms
          .iter()
          .all(|path| own.forms.iter().any(|base| folded_within(path, base)))
      })
}

fn folded_forms(path: &Path) -> Vec<FoldedPath> {
  [absolute_path(path), resolve_write_path(path)]
    .into_iter()
    .flatten()
    .map(|path| fold_path(&path))
    .collect()
}

/// Errors if `label` (the thread's, read on it) is set and a hard link at
/// `to` would give a file of its own folder (`from`, by where it really
/// is) a name outside that folder: the file, and every later write to it
/// through its own-folder name, would then be outside it. (Ende only.)
pub fn check_labelled_link(
  label: Option<&ThreadLabel>,
  from: &Path,
  to: &Path,
) -> Result<(), PermissionCheckError> {
  let Some(label) = label else {
    return Ok(());
  };
  let guard = prepared_guard().unwrap_or_default();
  let from_own = resolve_write_path(from)
    .is_some_and(|real| within_own_folder(&guard, label, &[fold_path(&real)]));
  if !from_own || within_own_folder(&guard, label, &folded_forms(to)) {
    return Ok(());
  }
  let access = format!("write access to \"{}\"", to.display());
  Err(PermissionCheckError::PermissionDenied(
    PermissionDeniedError {
      custom_message: Some(format!(
        "{}: Requires {access} to link \"{}\" there, which is in its own folder: a hard link would put a file of its own folder (and what is later written to it there) outside it, so no sandbox or extension may link out of its own folder",
        label.name(),
        from.display()
      )),
      access,
      name: "write",
      state: PermissionState::Denied,
    },
  ))
}

/// Whether the file at `path` has more than one name (hard links), on Unix.
#[allow(clippy::disallowed_methods, reason = "where a write really lands")]
fn has_other_names(path: &Path) -> bool {
  #[cfg(unix)]
  {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.nlink() > 1)
  }
  #[cfg(not(unix))]
  {
    let _ = path;
    false
  }
}

/// Errors if `label` (the thread's, read on it) is set and `mode` makes
/// `path` executable outside the label's own folder: an executable file is
/// a script a later run, or the user, may start, so no sandbox or
/// extension makes one where it may only write data. `None` for a file
/// whose path isn't known, which fails closed. Windows has no executable
/// bit. (Ende only.)
pub fn check_labelled_mode(
  label: Option<&ThreadLabel>,
  path: Option<&Path>,
  mode: u32,
) -> Result<(), PermissionCheckError> {
  let Some(label) = label else {
    return Ok(());
  };
  if !cfg!(unix) || mode & 0o111 == 0 {
    return Ok(());
  }
  let guard = prepared_guard().unwrap_or_default();
  // A file with another name may be executable under that name, wherever
  // it is, so it isn't made executable even in its own folder.
  if let Some(path) = path
    && within_own_folder(&guard, label, &folded_forms(path))
    && !has_other_names(path)
  {
    return Ok(());
  }
  let shown = path
    .map(|path| path.display().to_string())
    .unwrap_or_else(|| "a file".to_string());
  let access = format!("write access to \"{shown}\"");
  Err(PermissionCheckError::PermissionDenied(
    PermissionDeniedError {
      custom_message: Some(format!(
        "{}: Requires {access} to make it executable, which would make it a script a later run could start with the app's permissions, so no sandbox or extension may make a file executable outside its own folder",
        label.name()
      )),
      access,
      name: "write",
      state: PermissionState::Denied,
    },
  ))
}

/// Why a labelled thread may not write `requested`, if it may not: its
/// name, as written or where it really lands, is a config or lockfile name,
/// or it is a file that configures the app (see [`LabelledWriteGuard`]), or
/// it is the name of a file Ende could load as code outside the thread's
/// own folder (decided 2026-11-28): code a sandbox or extension writes
/// could run with the app's permissions on a later run, where the
/// in-process fence doesn't reach.
///
/// `resolved` is where a permission check resolved `requested` for the
/// operation, when it did: then that is where it really lands, rather than
/// where resolving it here finds it.
fn labelled_write_denial(
  requested: &Path,
  resolved: Option<&Path>,
) -> Option<PermissionCheckError> {
  let label = current_thread_label()?;
  LABELLED_WRITES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
  let guard = prepared_guard().unwrap_or_default();
  // The path as written (made absolute) and where it really lands: the
  // only paths resolved here.
  let paths = [
    absolute_path(requested),
    resolved
      .map(Path::to_path_buf)
      .or_else(|| resolve_write_path(requested)),
  ]
  .into_iter()
  .flatten()
  .collect::<Vec<_>>();
  let forms = paths.iter().map(|path| fold_path(path)).collect::<Vec<_>>();
  if let Some(written) = forms.first() {
    record_grant_targets(&guard, written);
  }
  let reason = if is_config_name(requested)
    || paths.iter().any(|path| is_config_name(path))
    || guard.config_files.iter().any(|file| file.holds(&forms))
  {
    "would configure or pin the app (a config file or lockfile Ende looks for, by any spelling), so no sandbox or extension may write it".to_string()
  } else if let Some(base) =
    guard.protected.iter().find(|base| base.holds(&forms))
  {
    format!(
      "is in {}, which holds the app's code or configuration (its vendor folder, node_modules, module cache, config, lockfile or import map), so no sandbox or extension may write there, whatever its grant",
      base.shown.display()
    )
  } else if let Some((owner, base)) = guard
    .own_folders
    .iter()
    .filter(|(owner, _)| *owner != label)
    .flat_map(|(owner, folders)| folders.iter().map(move |base| (owner, base)))
    .find(|(_, base)| base.holds(&forms))
  {
    format!(
      "is in {}, the folder of {}, so no other sandbox or extension may write there",
      base.shown.display(),
      owner_name(owner)
    )
  } else if (is_code_file_name(requested)
    || paths.iter().any(|path| is_code_file_name(path)))
    && !within_own_folder(&guard, &label, &forms)
  {
    "is a file Ende could load as code (by its extension), and no sandbox or extension may write code outside its own folder: it could run with the app's permissions on a later run".to_string()
  } else if has_other_names(resolved.unwrap_or(requested)) {
    "has more than one name (a hard link), so writing it would change it under its other names too, which may be outside what this sandbox or extension may write".to_string()
  } else {
    return None;
  };
  let access = format!("write access to \"{}\"", requested.display());
  Some(PermissionCheckError::PermissionDenied(
    PermissionDeniedError {
      custom_message: Some(format!(
        "{}: Requires {access}, which {reason}",
        label.name()
      )),
      access,
      name: "write",
      state: PermissionState::Denied,
    },
  ))
}

/// The labelled-write guard again for `requested` (when kept: a write on a
/// labelled thread), against where `checked` resolved it. The guard first
/// resolved `requested` on its own, before the permission check did; a
/// folder swapped in between would send the operation to a path the guard
/// never saw. (Ende only.)
fn labelled_write_recheck<'a>(
  requested: Option<&Path>,
  checked: CheckedPath<'a>,
) -> Result<CheckedPath<'a>, PermissionCheckError> {
  if let Some(requested) = requested
    && checked.canonicalized
    && let Some(err) =
      labelled_write_denial(requested, Some(&checked.path.path))
  {
    return Err(err);
  }
  Ok(checked)
}

/// Errors if the current thread is labelled (an extension's or a
/// sandbox's) and may not rename `from` to `to`, though each name passes
/// its own checks: a rename moves a whole folder, and what it holds lands
/// under `to`. So it is refused when `from` is a folder holding a file whose
/// name is a config or lockfile name (see [`is_config_name`]), a symlink
/// to a folder or to such a name, or anything the write guard protects (a
/// config file or lockfile in use, a protected path, another label's
/// folder); and when `to` holds one of those protected paths, existing or
/// not (a folder staged onto the missing parent of one). `label` is the
/// thread's, read on it: the folder may be walked on another thread.
///
/// When `from` is a folder, returns the symlinks in it, at any depth, for
/// the caller to check where each will lead from its new place; `None`
/// when it isn't one (or on the app's thread). (Ende only: Deno has no
/// labelled threads.)
pub fn check_labelled_rename(
  label: Option<&ThreadLabel>,
  from: &Path,
  to: &Path,
) -> Result<Option<Vec<HeldLink>>, PermissionCheckError> {
  let Some(label) = label else {
    return Ok(None);
  };
  rename_denial(label, &prepared_guard().unwrap_or_default(), from, to)
}

/// A symlink in a folder an extension or a sandbox moves (see
/// [`check_labelled_rename`]). (Ende only.)
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldLink {
  /// Its path inside the folder.
  pub within: PathBuf,
  /// Its target, as stored in the link.
  pub target: PathBuf,
}

/// The denial of a move of `from` to `to` on the thread of `label` (an
/// extension's or a sandbox's), for `reason`, worded as
/// [`check_labelled_rename`] words one. (Ende only.)
pub fn labelled_move_denial(
  label: &ThreadLabel,
  from: &Path,
  to: &Path,
  reason: &str,
) -> PermissionCheckError {
  let access = format!("write access to \"{}\"", to.display());
  PermissionCheckError::PermissionDenied(PermissionDeniedError {
    custom_message: Some(format!(
      "{}: Requires {access} to move \"{}\" there, but {reason}, so no sandbox or extension may move it",
      label.name(),
      from.display()
    )),
    access,
    name: "write",
    state: PermissionState::Denied,
  })
}

/// [`check_labelled_rename`] against `guard`.
fn rename_denial(
  label: &ThreadLabel,
  guard: &PreparedGuard,
  from: &Path,
  to: &Path,
) -> Result<Option<Vec<HeldLink>>, PermissionCheckError> {
  let deny =
    |reason: String| Err(labelled_move_denial(label, from, to, &reason));
  let forms_of = |path: &Path| {
    [absolute_path(path), resolve_write_path(path)]
      .into_iter()
      .flatten()
      .map(|path| fold_path(&path))
      .collect::<Vec<_>>()
  };
  let protected = guard.config_files.iter().chain(&guard.protected).chain(
    guard
      .own_folders
      .iter()
      .filter(|(owner, _)| owner != label)
      .flat_map(|(_, folders)| folders),
  );
  let (from_forms, to_forms) = (forms_of(from), forms_of(to));
  for base in protected {
    let inside = |forms: &[FoldedPath]| {
      base
        .forms
        .iter()
        .any(|base| forms.iter().any(|path| folded_within(base, path)))
    };
    if inside(&from_forms) {
      return deny(format!(
        "it holds {}, which configures or holds the app, or is another sandbox's or extension's folder",
        base.shown.display()
      ));
    }
    if inside(&to_forms) {
      return deny(format!(
        "\"{}\" holds {}, which configures or holds the app, or is another sandbox's or extension's folder",
        to.display(),
        base.shown.display()
      ));
    }
  }
  let code_too = !within_own_folder(guard, label, &to_forms);
  config_in_folder(from, code_too).or_else(|found| deny(format!(
    "it holds {}, a config file or lockfile Ende looks for (by any spelling), a file Ende could load as code or an executable file (outside its own folder), or a link it can't look into",
    found.display()
  )))
}

/// The first entry in the folder `dir` (if it is one, not followed if it
/// is a symlink), at any depth, whose name is a config or lockfile name,
/// or that is a symlink to a folder or to such a name, as `Err`. A folder
/// that can't be read counts as one too, and so does a link that can't be
/// read or leads nowhere: it fails closed.
///
/// With `code_too` (a move out of the thread's own folder), also the first
/// file whose name is that of a code file, or that is executable on Unix:
/// moving it out would make code where the thread may only write data. A
/// moved file (not a folder) is checked for its executable bit.
///
/// Otherwise the symlinks the folder holds, at any depth, by name (see
/// [`check_labelled_rename`]); `None` when `dir` isn't a folder.
#[allow(clippy::disallowed_methods, reason = "walks the folder being moved")]
fn config_in_folder(
  dir: &Path,
  code_too: bool,
) -> Result<Option<Vec<HeldLink>>, PathBuf> {
  let Ok(metadata) = std::fs::symlink_metadata(dir) else {
    return Ok(None);
  };
  let is_code = |path: &Path, metadata: &std::fs::Metadata| {
    code_too && (is_code_file_name(path) || is_executable(metadata))
  };
  if !metadata.is_dir() {
    // A file's own new name is checked as a write of `to`.
    if code_too && is_executable(&metadata) {
      return Err(dir.to_path_buf());
    }
    return Ok(None);
  }
  let mut links = Vec::new();
  let mut pending = vec![dir.to_path_buf()];
  while let Some(folder) = pending.pop() {
    let Ok(entries) = std::fs::read_dir(&folder) else {
      return Err(folder);
    };
    let Ok(mut entries) = entries.collect::<Result<Vec<_>, _>>() else {
      return Err(folder);
    };
    // By name, so the entry a refusal names is the same on every file system
    // (APFS lists folders sorted, ext4 doesn't). (Ende only.)
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
      let path = entry.path();
      if is_config_name(&path) {
        return Err(path);
      }
      let Ok(kind) = entry.file_type() else {
        return Err(path);
      };
      if code_too && kind.is_file() {
        let Ok(metadata) = entry.metadata() else {
          return Err(path);
        };
        if is_code(&path, &metadata) {
          return Err(path);
        }
      }
      if kind.is_symlink() {
        let target = std::fs::canonicalize(&path).ok();
        if target.as_ref().is_none_or(|target| {
          is_config_name(target)
            || (code_too
              && (is_code_file_name(&path) || is_code_file_name(target)))
            || std::fs::metadata(target).is_ok_and(|m| m.is_dir())
        }) {
          return Err(path);
        }
        let (Ok(within), Ok(target)) =
          (path.strip_prefix(dir), std::fs::read_link(&path))
        else {
          return Err(path);
        };
        links.push(HeldLink {
          within: within.to_path_buf(),
          target,
        });
      } else if kind.is_dir() {
        pending.push(path);
      }
    }
  }
  Ok(Some(links))
}

/// Whether a file has an executable bit set (Unix only).
fn is_executable(metadata: &std::fs::Metadata) -> bool {
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
  }
  #[cfg(not(unix))]
  {
    let _ = metadata;
    false
  }
}

fn owner_name(owner: &ThreadLabel) -> String {
  match owner {
    ThreadLabel::Sandbox(rule) => format!("isolate[\"{rule}\"]"),
    ThreadLabel::Extension(name) => format!("extension \"{name}\""),
  }
}

/// `path` made absolute against the current directory and normalized,
/// without resolving symlinks.
#[allow(clippy::disallowed_methods, reason = "where a path is written")]
fn absolute_path(path: &Path) -> Option<PathBuf> {
  let path = if path.is_absolute() {
    path.to_path_buf()
  } else {
    std::env::current_dir().ok()?.join(path)
  };
  Some(normalize_path(Cow::Owned(path)).into_owned())
}

/// Whether `path` is `base` or inside it, comparing each component as a
/// case-folding file system would (see [`folded_file_name`]). Folding on a
/// case-sensitive volume only protects more.
pub fn path_within(path: &Path, base: &Path) -> bool {
  folded_within(&fold_path(path), &fold_path(base))
}

/// Errors unless the current thread may load the module at `path` as code:
/// nothing loads code from where a sandbox or extension may write (its
/// scoped write grant), except that sandbox or extension from its own
/// folder. The message says why.
pub fn check_code_load(path: &Path) -> Result<(), String> {
  let any_handle_writes = handle_writes().is_some();
  let guard = prepared_guard();
  if !any_handle_writes
    && guard.as_ref().is_none_or(|guard| guard.writable.is_empty())
  {
    return Ok(());
  }
  // The module as named and where it really is; each grant as written,
  // where it resolved at start, and where it resolves now: a grant's folder
  // swapped for a symlink, another spelling or another target is still
  // covered. Names are compared folded.
  let forms = [absolute_path(path), resolve_write_path(path)]
    .into_iter()
    .flatten()
    .map(|path| fold_path(&path))
    .collect::<Vec<_>>();
  // What a sandbox wrote through a root the app passed it: no one loads it
  // as code.
  if any_handle_writes && written_through_handle(&forms) {
    return Err(format!(
      "\"{}\" was written by a sandbox through an Ende.Root, and the app never loads code a sandbox or extension may have written",
      path.display()
    ));
  }
  let Some(guard) = guard else {
    return Ok(());
  };
  let live = live_grant_forms(&guard);
  let targets = match GRANT_TARGETS.lock() {
    Ok(targets) => targets.clone(),
    Err(poisoned) => poisoned.into_inner().clone(),
  };
  let label = current_thread_label();
  for (index, ((owner, _, grant), now)) in
    guard.writable.iter().zip(live).enumerate()
  {
    let within =
      |base: &FoldedPath| forms.iter().any(|path| folded_within(path, base));
    let covered = grant.holds(&forms)
      || now.as_ref().is_some_and(within)
      || targets
        .iter()
        .any(|(i, target)| *i == index && within(target));
    if !covered {
      continue;
    }
    let own = label.as_ref() == Some(owner)
      && guard
        .own_folders
        .iter()
        .filter(|(label, _)| label == owner)
        .flat_map(|(_, folders)| folders)
        .any(|own| {
          forms
            .iter()
            .all(|path| own.forms.iter().any(|base| folded_within(path, base)))
        });
    if own {
      continue;
    }
    return Err(format!(
      "\"{}\" is in {}, which {} may write, and the app never loads code from a folder a sandbox or extension can write",
      path.display(),
      grant.shown.display(),
      owner_name(owner)
    ));
  }
  Ok(())
}

/// Refuses `api` on a labelled thread (an extension's or a sandbox's): it
/// changes state the whole process shares, like the working directory.
pub fn check_not_labelled(
  api: &str,
  what: &str,
) -> Result<(), PermissionCheckError> {
  let Some(label) = current_thread_label() else {
    return Ok(());
  };
  Err(PermissionCheckError::PermissionDenied(
    PermissionDeniedError {
      access: api.to_string(),
      name: "sys",
      custom_message: Some(format!(
        "{}: {api} {what}, so sandboxed code and extensions can't call it",
        label.name()
      )),
      state: PermissionState::Denied,
    },
  ))
}

/// The denial of a sandbox's own check: its grant lacks the permission, or
/// denies it (its deny lists, or a path no sandbox may write).
fn sandbox_denied_message(
  rule: &str,
  access: &str,
  name: &'static str,
  state: PermissionState,
) -> String {
  match state {
    PermissionState::Denied | PermissionState::DeniedPartial => format!(
      "{rule}: Requires {access}, which is denied to this sandbox: by a deny list in isolate[\"{rule}\"].permissions, or because no sandbox may write the app's config, lockfile, vendor folder, module cache or code"
    ),
    _ => format!(
      "{rule}: Requires {access}; grant it in ende.json under isolate[\"{rule}\"].permissions.{name}"
    ),
  }
}

/// The denial of a sandbox's own check that its grant allows but the
/// manifests of the entries `withholding` don't ask for.
fn sandbox_manifest_denied_message(
  access: &str,
  withholding: &[&str],
) -> String {
  let rule = current_sandbox_label().unwrap_or_default();
  let manifests = match withholding {
    [entry] => format!("the manifest of {entry} doesn't"),
    entries => format!("the manifests of {} don't", entries.join(" and ")),
  };
  format!(
    "{rule}: Requires {access}, which {manifests} request. isolate[\"{rule}\"]'s grant in ende.json allows it, but a sandbox gets only what its packages' manifests ask for"
  )
}

/// The denial of the app's check on behalf of a sandbox: the sandbox's grant
/// allows it, but the app itself may not (never had it, revoked it, or
/// denies it), and a sandbox never gets more than the app.
fn sandbox_app_denied_message(access: &str, name: &'static str) -> String {
  let rule = current_sandbox_label().unwrap_or_default();
  format!(
    "{rule}: Requires {access}, which the app itself isn't allowed. isolate[\"{rule}\"] can only narrow the app's permissions; {}",
    format_permission_error(name)
  )
}

/// The denial of an enclosing sandbox's check on behalf of a sandbox nested
/// in it: the nested sandbox's grant allows it, but the sandbox of
/// `isolate[outer]`, whose package imports it, may not.
fn sandbox_enclosing_denied_message(
  access: &str,
  name: &'static str,
  outer: &str,
) -> String {
  let rule = current_sandbox_label().unwrap_or_default();
  format!(
    "{rule}: Requires {access}, which isolate[\"{outer}\"] isn't allowed. isolate[\"{rule}\"] is imported from inside the sandbox of isolate[\"{outer}\"], so it can only narrow that sandbox's permissions; grant it in ende.json under isolate[\"{outer}\"].permissions.{name} too"
  )
}

/// What a permission error tells the user to do: run again with the flag, or,
/// in a standalone app, build it again with the flag using `subcommand`.
fn permission_flag_hint(name: &str, subcommand: Option<&str>) -> String {
  match subcommand {
    Some(subcommand) => format!(
      "specify the required permissions during compilation using `ende {subcommand} --allow-{name}`"
    ),
    None => format!("run again with the --allow-{name} flag"),
  }
}

fn write_audit<T>(flag_name: &str, value: T)
where
  T: Serialize,
{
  let Some(sink) = AUDIT_SINK.get() else {
    return;
  };

  let get_stack = MAYBE_CURRENT_STACKTRACE.lock();
  let stack = get_stack.as_ref().map(|s| s());

  match sink {
    AuditSink::File(file) => {
      let mut file = file.lock();

      let mut map = serde_json::Map::with_capacity(6);
      let _ = map.insert("v".into(), serde_json::Value::Number(1.into()));
      let _ = map.insert(
        "datetime".into(),
        #[allow(
          clippy::disallowed_methods,
          reason = "TODO: support passing in a sys here"
        )]
        serde_json::Value::String(
          chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ),
      );
      let _ = map.insert(
        "permission".into(),
        serde_json::to_value(flag_name).unwrap(),
      );
      let _ = map.insert("value".into(), serde_json::to_value(&value).unwrap());

      if let Some(ref stack) = stack {
        let _ =
          map.insert("stack".into(), serde_json::to_value(stack).unwrap());
      }

      let _ = file.write_all(
        format!("{}\n", serde_json::to_string(&map).unwrap()).as_bytes(),
      );
    }
    AuditSink::Otel(report_fn) => {
      let value_str = serde_json::to_value(&value)
        .map(|v| match v {
          serde_json::Value::String(s) => s,
          other => other.to_string(),
        })
        .unwrap_or_default();

      report_fn(flag_name, &value_str, stack.as_deref());
    }
  }
}

/// Fast exit from permission check routines if this permission
/// is in the "fully-granted" state.
macro_rules! audit_and_skip_check_if_is_permission_fully_granted {
  ($this:expr, $flag_name:expr, $value:expr) => {
    write_audit($flag_name, $value);

    if $this.is_allow_all() {
      return Ok(());
    }
  };
}

static DEBUG_LOG_ENABLED: Lazy<bool> =
  Lazy::new(|| log::log_enabled!(log::Level::Debug));

/// Quadri-state value for storing permission state
#[derive(
  Eq, PartialEq, Default, Debug, Clone, Copy, Deserialize, PartialOrd,
)]
pub enum PermissionState {
  Granted = 0,
  GrantedPartial = 1,
  #[default]
  Prompt = 2,
  Denied = 3,
  DeniedPartial = 4,
  Ignored = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAccessKind {
  Read,
  ReadNoFollow,
  /// (Ende only.) A read of a path's last component itself, not following
  /// it if it is a symlink (lstat, readLink), where the folder holding it
  /// is resolved: the operation gets that folder's real path joined with
  /// the last component, and deny rules match that path.
  ReadNoFollowLeaf,
  Write,
  WriteNoFollow,
  /// (Ende only.) As [`Self::ReadNoFollowLeaf`], for a write of a path's
  /// last component itself (mkdir, remove, truncate, and where a rename,
  /// link or symlink creates its new name).
  WriteNoFollowLeaf,
  ReadWrite,
  ReadWriteNoFollow,
  /// (Ende only.) As [`Self::ReadNoFollowLeaf`], for a read and write of a
  /// path's last component itself (what a rename moves, what a link
  /// links).
  ReadWriteNoFollowLeaf,
}

impl OpenAccessKind {
  pub fn is_no_follow(&self) -> bool {
    match self {
      OpenAccessKind::ReadNoFollow
      | OpenAccessKind::ReadNoFollowLeaf
      | OpenAccessKind::WriteNoFollow
      | OpenAccessKind::WriteNoFollowLeaf
      | OpenAccessKind::ReadWriteNoFollow
      | OpenAccessKind::ReadWriteNoFollowLeaf => true,
      OpenAccessKind::Read
      | OpenAccessKind::Write
      | OpenAccessKind::ReadWrite => false,
    }
  }

  /// (Ende only.) Whether the check resolves only the folder holding the
  /// path's last component, which it keeps as written (see
  /// [`Self::ReadNoFollowLeaf`]).
  pub fn is_leaf(&self) -> bool {
    match self {
      OpenAccessKind::ReadNoFollowLeaf
      | OpenAccessKind::WriteNoFollowLeaf
      | OpenAccessKind::ReadWriteNoFollowLeaf => true,
      OpenAccessKind::Read
      | OpenAccessKind::ReadNoFollow
      | OpenAccessKind::Write
      | OpenAccessKind::WriteNoFollow
      | OpenAccessKind::ReadWrite
      | OpenAccessKind::ReadWriteNoFollow => false,
    }
  }

  pub fn is_read(&self) -> bool {
    match self {
      OpenAccessKind::Read
      | OpenAccessKind::ReadNoFollow
      | OpenAccessKind::ReadNoFollowLeaf
      | OpenAccessKind::ReadWrite
      | OpenAccessKind::ReadWriteNoFollow
      | OpenAccessKind::ReadWriteNoFollowLeaf => true,
      OpenAccessKind::Write
      | OpenAccessKind::WriteNoFollow
      | OpenAccessKind::WriteNoFollowLeaf => false,
    }
  }

  pub fn is_write(&self) -> bool {
    match self {
      OpenAccessKind::Read
      | OpenAccessKind::ReadNoFollow
      | OpenAccessKind::ReadNoFollowLeaf => false,
      OpenAccessKind::Write
      | OpenAccessKind::WriteNoFollow
      | OpenAccessKind::WriteNoFollowLeaf
      | OpenAccessKind::ReadWrite
      | OpenAccessKind::ReadWriteNoFollow
      | OpenAccessKind::ReadWriteNoFollowLeaf => true,
    }
  }
}

#[derive(Debug)]
pub struct PathWithRequested<'a> {
  pub path: Cow<'a, Path>,
  /// Custom requested display name when differs from resolved.
  pub requested: Option<Cow<'a, str>>,
}

impl<'a> PathWithRequested<'a> {
  pub fn only_path(path: Cow<'a, Path>) -> Self {
    Self {
      path,
      requested: None,
    }
  }

  pub fn display(&self) -> std::path::Display<'_> {
    match &self.requested {
      Some(requested) => Path::new(requested.as_ref()).display(),
      None => self.path.display(),
    }
  }

  pub fn as_owned(&self) -> PathBufWithRequested {
    PathBufWithRequested {
      path: self.path.to_path_buf(),
      requested: self.requested.as_ref().map(|r| r.to_string()),
    }
  }

  pub fn into_owned(self) -> PathBufWithRequested {
    PathBufWithRequested {
      path: self.path.into_owned(),
      requested: self.requested.map(|r| r.into_owned()),
    }
  }
}

impl Deref for PathWithRequested<'_> {
  type Target = Path;

  fn deref(&self) -> &Self::Target {
    &self.path
  }
}

impl AsRef<Path> for PathWithRequested<'_> {
  fn as_ref(&self) -> &Path {
    &self.path
  }
}

impl<'a> AsRef<PathWithRequested<'a>> for PathWithRequested<'a> {
  fn as_ref(&self) -> &PathWithRequested<'a> {
    self
  }
}

#[derive(Debug, Clone)]
pub struct PathBufWithRequested {
  pub path: PathBuf,
  /// Custom requested display name when differs from resolved.
  pub requested: Option<String>,
}

impl PathBufWithRequested {
  pub fn only_path(path: PathBuf) -> Self {
    Self {
      path,
      requested: None,
    }
  }

  pub fn as_path_with_requested(&self) -> PathWithRequested<'_> {
    PathWithRequested {
      path: Cow::Borrowed(self.path.as_path()),
      requested: self.requested.as_deref().map(Cow::Borrowed),
    }
  }
}

impl Deref for PathBufWithRequested {
  type Target = Path;

  fn deref(&self) -> &Self::Target {
    &self.path
  }
}

#[derive(Debug)]
pub struct CheckedPath<'a> {
  // these are private to prevent someone constructing this outside the crate
  path: PathWithRequested<'a>,
  canonicalized: bool,
}

impl<'a> CheckedPath<'a> {
  pub fn unsafe_new(path: Cow<'a, Path>) -> Self {
    Self {
      path: PathWithRequested {
        path,
        requested: None,
      },
      canonicalized: false,
    }
  }

  pub fn canonicalized(&self) -> bool {
    self.canonicalized
  }

  pub fn display(&self) -> std::path::Display<'_> {
    self.path.display()
  }

  pub fn into_path_with_requested(self) -> PathWithRequested<'a> {
    self.path
  }

  pub fn as_owned(&self) -> CheckedPathBuf {
    CheckedPathBuf {
      path: self.path.as_owned(),
      canonicalized: self.canonicalized,
      resolved: false,
    }
  }

  pub fn into_owned(self) -> CheckedPathBuf {
    CheckedPathBuf {
      path: self.path.into_owned(),
      canonicalized: self.canonicalized,
      resolved: false,
    }
  }

  pub fn into_path(self) -> Cow<'a, Path> {
    self.path.path
  }

  pub fn into_owned_path(self) -> PathBuf {
    self.path.path.into_owned()
  }
}

impl<'a> AsRef<PathWithRequested<'a>> for CheckedPath<'a> {
  fn as_ref(&self) -> &PathWithRequested<'a> {
    &self.path
  }
}

impl Deref for CheckedPath<'_> {
  type Target = Path;

  fn deref(&self) -> &Self::Target {
    &self.path.path
  }
}

impl AsRef<Path> for CheckedPath<'_> {
  fn as_ref(&self) -> &Path {
    &self.path.path
  }
}

#[derive(Debug, Clone)]
pub struct CheckedPathBuf {
  path: PathBufWithRequested,
  canonicalized: bool,
  /// (Ende only.) Whether the check found where the file is (it resolved,
  /// so the file was there then). See [`Self::resolved`].
  resolved: bool,
}

impl CheckedPathBuf {
  pub fn unsafe_new(path: PathBuf) -> Self {
    Self {
      path: PathBufWithRequested::only_path(path),
      canonicalized: false,
      resolved: false,
    }
  }

  /// (Ende only.) Whether the check found where the file is:
  /// [`PermissionsContainer::check_file_import`] resolved the path (or was
  /// given where an open landed). `false` for a path returned as written: a
  /// missing file, one that couldn't be resolved, any path under `-A`.
  pub fn resolved(&self) -> bool {
    self.resolved
  }

  pub fn as_checked_path(&self) -> CheckedPath<'_> {
    CheckedPath {
      path: self.path.as_path_with_requested(),
      canonicalized: self.canonicalized,
    }
  }

  pub fn into_path_buf(self) -> PathBuf {
    self.path.path
  }
}

impl Deref for CheckedPathBuf {
  type Target = Path;

  fn deref(&self) -> &Self::Target {
    &self.path.path
  }
}

impl AsRef<Path> for CheckedPathBuf {
  fn as_ref(&self) -> &Path {
    &self.path.path
  }
}

/// `AllowPartial` prescribes how to treat a permission which is partially
/// denied due to a `--deny-*` flag affecting a subscope of the queried
/// permission.
///
/// `TreatAsGranted` is used in place of `TreatAsPartialGranted` when we don't
/// want to wastefully check for partial denials when, say, checking read
/// access for a file.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[allow(clippy::enum_variant_names, reason = "more clear")]
enum AllowPartial {
  TreatAsGranted,
  TreatAsDenied,
  TreatAsPartialGranted,
}

impl From<bool> for AllowPartial {
  fn from(value: bool) -> Self {
    if value {
      Self::TreatAsGranted
    } else {
      Self::TreatAsDenied
    }
  }
}

struct PromptOptions<'a> {
  name: &'static str,
  msg: &'a str,
  api_name: Option<&'a str>,
  info: Option<&'a str>,
  is_unary: bool,
}

impl PermissionState {
  #[inline(always)]
  fn log_perm_access(
    name: &'static str,
    info: impl FnOnce() -> Option<String>,
  ) {
    // Eliminates log overhead (when logging is disabled),
    // log_enabled!(Debug) check in a hot path still has overhead
    // TODO(AaronO): generalize or upstream this optimization
    if *DEBUG_LOG_ENABLED {
      // (Ende only.) No glyph.
      log::debug!(
        "{}",
        colors::bold(&format!(
          "Granted {}",
          Self::fmt_access(name, info().as_deref())
        ))
      );
    }
  }

  fn fmt_access(name: &'static str, info: Option<&str>) -> String {
    format!(
      "{} access{}",
      name,
      info.map(|info| format!(" to {info}")).unwrap_or_default(),
    )
  }

  fn permission_denied_error(
    name: &'static str,
    info: Option<&str>,
    state: PermissionState,
  ) -> PermissionDeniedError {
    PermissionDeniedError {
      access: Self::fmt_access(name, info),
      name,
      custom_message: None,
      state,
    }
  }

  fn prompt(
    options: PromptOptions<'_>,
  ) -> (Result<(), PermissionDeniedError>, bool) {
    let PromptOptions {
      name,
      msg,
      api_name,
      info,
      is_unary,
    } = options;
    match permission_prompt(msg, name, api_name, is_unary) {
      PromptResponse::Allow => {
        Self::log_perm_access(name, || info.map(|i| i.to_string()));
        (Ok(()), false)
      }
      PromptResponse::AllowAll => {
        Self::log_perm_access(name, || info.map(|i| i.to_string()));
        (Ok(()), true)
      }
      PromptResponse::Deny => (
        Err(Self::permission_denied_error(
          name,
          info,
          PermissionState::Denied,
        )),
        false,
      ),
    }
  }

  #[inline]
  fn check(
    self,
    name: &'static str,
    api_name: Option<&str>,
    stringify_value_fn: impl Fn() -> Option<String>,
    info: impl Fn() -> Option<String>,
    prompt: bool,
  ) -> (Result<(), PermissionDeniedError>, bool, bool) {
    // A sandbox's own check already asked the broker; checking the app's
    // container on its behalf doesn't ask again.
    let response = if in_app_check() {
      None
    } else {
      maybe_check_with_broker(name, &stringify_value_fn)
    };
    match broker_decision(response, current_thread_label().is_some()) {
      BrokerDecision::Allow => {
        Self::log_perm_access(name, info);
        return (Ok(()), false, false);
      }
      BrokerDecision::Deny { message } => {
        return (
          Err(PermissionDeniedError {
            access: Self::fmt_access(name, info().as_deref()),
            name,
            custom_message: message,
            state: PermissionState::Denied,
          }),
          false,
          false,
        );
      }
      BrokerDecision::OwnState => {}
    }

    match self {
      PermissionState::Granted => {
        Self::log_perm_access(name, info);
        (Ok(()), false, false)
      }
      // A sandbox never prompts, not even through the app's container.
      PermissionState::Prompt
        if prompt && current_sandbox_label().is_none() =>
      {
        let info = info();
        let msg = StringBuilder::<String>::build(|builder| {
          builder.append(name);
          builder.append(" access");
          if let Some(info) = &info {
            builder.append(" to ");
            builder.append(info);
          }
        })
        .unwrap();
        let (result, is_allow_all) = Self::prompt(PromptOptions {
          name,
          msg: &msg,
          api_name,
          info: info.as_deref(),
          is_unary: true,
        });
        (result, true, is_allow_all)
      }
      state => {
        let err = Self::permission_denied_error(name, info().as_deref(), state);
        (Err(err), false, false)
      }
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnitPermission {
  pub name: &'static str,
  pub description: &'static str,
  pub state: PermissionState,
  pub prompt: bool,
}

impl UnitPermission {
  pub fn query(&self) -> PermissionState {
    self.state
  }

  pub fn request(&mut self) -> PermissionState {
    if self.state == PermissionState::Prompt {
      if PromptResponse::Allow
        == permission_prompt(
          &format!("access to {}", self.description),
          self.name,
          Some("Ende.permissions.query()"),
          false,
        )
      {
        self.state = PermissionState::Granted;
      } else {
        self.state = PermissionState::Denied;
      }
    }
    self.state
  }

  pub fn revoke(&mut self) -> PermissionState {
    if self.state == PermissionState::Granted {
      self.state = PermissionState::Prompt;
    }
    self.state
  }

  pub fn check(
    &mut self,
    stringify_value_fn: impl Fn() -> Option<String>,
    info: impl Fn() -> Option<String>,
  ) -> Result<(), PermissionDeniedError> {
    let (result, prompted, _is_allow_all) =
      self
        .state
        .check(self.name, None, stringify_value_fn, info, self.prompt);
    if prompted {
      if result.is_ok() {
        self.state = PermissionState::Granted;
      } else {
        self.state = PermissionState::Denied;
      }
    }
    result
  }
}

/// A normalized environment variable name. On Windows this will
/// be uppercase and on other platforms it will stay as-is.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Ord, PartialOrd)]
pub struct EnvVarName {
  inner: String,
}

impl EnvVarName {
  pub fn new(env: Cow<'_, str>) -> Self {
    EnvVarNameRef::new(env).into_owned()
  }

  pub fn as_env_var_name_ref(&self) -> EnvVarNameRef<'static> {
    EnvVarNameRef {
      inner: Cow::Owned(self.inner.clone()),
    }
  }
}

impl AsRef<str> for EnvVarName {
  fn as_ref(&self) -> &str {
    self.inner.as_ref()
  }
}

/// A normalized environment variable name. On Windows this will
/// be uppercase and on other platforms it will stay as-is.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct EnvVarNameRef<'a> {
  inner: Cow<'a, str>,
}

impl<'a> EnvVarNameRef<'a> {
  pub fn new(env: Cow<'a, str>) -> Self {
    Self {
      inner: if cfg!(windows) {
        Cow::Owned(env.to_uppercase())
      } else {
        env
      },
    }
  }

  pub fn into_owned(self) -> EnvVarName {
    EnvVarName {
      inner: self.inner.into_owned(),
    }
  }
}

impl AsRef<str> for EnvVarNameRef<'_> {
  fn as_ref(&self) -> &str {
    self.inner.as_ref()
  }
}

impl PartialEq<EnvVarNameRef<'_>> for EnvVarName {
  fn eq(&self, other: &EnvVarNameRef<'_>) -> bool {
    self.inner == other.inner
  }
}

pub trait AllowDescriptor: Debug + Eq + Clone + Hash {
  type QueryDesc<'a>: QueryDescriptor<AllowDesc = Self, DenyDesc = Self::DenyDesc>;
  type DenyDesc: DenyDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering;
  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering;
}

pub trait DenyDescriptor: Debug + Eq + Clone + Hash {
  fn cmp_deny(&self, other: &Self) -> Ordering;
}

pub trait QueryDescriptor: Debug {
  type AllowDesc: AllowDescriptor;
  type DenyDesc: DenyDescriptor;

  fn flag_name() -> &'static str;
  fn display_name(&self) -> Cow<'_, str>;

  fn from_allow(allow: &Self::AllowDesc) -> Self;

  fn as_allow(&self) -> Option<Self::AllowDesc>;
  fn as_deny(&self) -> Self::DenyDesc;

  /// Generic check function to check this descriptor against a `UnaryPermission`.
  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError>;

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool;
  fn matches_deny(&self, other: &Self::DenyDesc) -> bool;

  /// Gets if this query descriptor should revoke the provided allow descriptor.
  fn revokes(&self, other: &Self::AllowDesc) -> bool;
  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool;
  fn overlaps_deny(&self, other: &Self::DenyDesc) -> bool;
}

fn format_display_name(display_name: Cow<'_, str>) -> Cow<'_, str> {
  if display_name.starts_with('<') && display_name.ends_with('>') {
    display_name
  } else {
    Cow::Owned(format!("\"{}\"", display_name))
  }
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum AllowOrDenyDescRef<'a, TAllowDesc: AllowDescriptor> {
  Allow(&'a TAllowDesc),
  Deny {
    desc: &'a TAllowDesc::DenyDesc,
    order: u8,
  },
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum UnaryPermissionDesc<TAllowDesc: AllowDescriptor> {
  Granted(TAllowDesc),
  FlagDenied(TAllowDesc::DenyDesc),
  FlagIgnored(TAllowDesc::DenyDesc),
  PromptDenied(TAllowDesc::DenyDesc),
}

impl<TAllowDesc: AllowDescriptor> std::cmp::PartialOrd
  for UnaryPermissionDesc<TAllowDesc>
{
  fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
    Some(self.cmp(other))
  }
}

impl<TAllowDesc: AllowDescriptor> std::cmp::Ord
  for UnaryPermissionDesc<TAllowDesc>
{
  fn cmp(&self, other: &Self) -> Ordering {
    match self.allow_or_deny_desc() {
      AllowOrDenyDescRef::Allow(self_desc) => {
        match other.allow_or_deny_desc() {
          AllowOrDenyDescRef::Allow(other_desc) => {
            self_desc.cmp_allow(other_desc)
          }
          AllowOrDenyDescRef::Deny {
            desc: other_desc, ..
          } => match self_desc.cmp_deny(other_desc) {
            Ordering::Equal => {
              self.kind_precedence().cmp(&other.kind_precedence())
            }
            ord => ord,
          },
        }
      }
      AllowOrDenyDescRef::Deny {
        desc: self_desc,
        order: self_order,
      } => {
        match other.allow_or_deny_desc() {
          AllowOrDenyDescRef::Allow(other_desc) => {
            match other_desc.cmp_deny(self_desc) {
              Ordering::Equal => {
                self.kind_precedence().cmp(&other.kind_precedence())
              }
              // flip because we compared the other to self above
              Ordering::Less => Ordering::Greater,
              Ordering::Greater => Ordering::Less,
            }
          }
          AllowOrDenyDescRef::Deny {
            desc: other_desc,
            order: other_order,
          } => match self_desc.cmp_deny(other_desc) {
            Ordering::Equal => self_order.cmp(&other_order),
            ordering => ordering,
          },
        }
      }
    }
  }
}

impl<TAllowDesc: AllowDescriptor> UnaryPermissionDesc<TAllowDesc> {
  fn allow_or_deny_desc(&self) -> AllowOrDenyDescRef<'_, TAllowDesc> {
    match self {
      UnaryPermissionDesc::Granted(desc) => AllowOrDenyDescRef::Allow(desc),
      UnaryPermissionDesc::FlagDenied(desc) => {
        AllowOrDenyDescRef::Deny { desc, order: 0 }
      }
      UnaryPermissionDesc::PromptDenied(desc) => {
        AllowOrDenyDescRef::Deny { desc, order: 1 }
      }
      UnaryPermissionDesc::FlagIgnored(desc) => {
        AllowOrDenyDescRef::Deny { desc, order: 2 }
      }
    }
  }

  fn kind_precedence(&self) -> u8 {
    match self {
      UnaryPermissionDesc::FlagDenied(_) => 0,
      UnaryPermissionDesc::PromptDenied(_) => 1,
      UnaryPermissionDesc::FlagIgnored(_) => 2,
      UnaryPermissionDesc::Granted(_) => 3,
    }
  }
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct UnaryPermissionDescriptors<TAllowDesc: AllowDescriptor> {
  inner: Vec<UnaryPermissionDesc<TAllowDesc>>,
  has_flag_denied: bool,
  has_prompt_denied: bool,
  has_flag_ignored: bool,
}

impl<TAllowDesc: AllowDescriptor> Default
  for UnaryPermissionDescriptors<TAllowDesc>
{
  fn default() -> Self {
    Self {
      inner: Default::default(),
      has_flag_denied: false,
      has_prompt_denied: false,
      has_flag_ignored: false,
    }
  }
}

impl<TAllowDesc: AllowDescriptor> UnaryPermissionDescriptors<TAllowDesc> {
  pub fn with_capacity(capacity: usize) -> Self {
    Self {
      inner: Vec::with_capacity(capacity),
      ..Default::default()
    }
  }

  pub fn iter(&self) -> impl Iterator<Item = &UnaryPermissionDesc<TAllowDesc>> {
    self.inner.iter()
  }

  pub fn has_any_denied_or_ignored(&self) -> bool {
    self.has_flag_denied || self.has_prompt_denied || self.has_flag_ignored
  }

  pub fn has_prompt_denied(&self) -> bool {
    self.has_prompt_denied
  }

  pub fn insert(&mut self, item: UnaryPermissionDesc<TAllowDesc>) {
    match &item {
      UnaryPermissionDesc::Granted(_) => {}
      UnaryPermissionDesc::FlagDenied(_) => {
        self.has_flag_denied = true;
      }
      UnaryPermissionDesc::FlagIgnored(_) => {
        self.has_flag_ignored = true;
      }
      UnaryPermissionDesc::PromptDenied(_) => {
        self.has_prompt_denied = true;
      }
    }
    if let Err(insert_index) = self.inner.binary_search(&item) {
      self.inner.insert(insert_index, item);
    }
  }

  pub fn revoke_granted(&mut self, desc: &TAllowDesc::QueryDesc<'_>) {
    self.inner.retain(|v| match v {
      UnaryPermissionDesc::Granted(v) => !desc.revokes(v),
      UnaryPermissionDesc::FlagDenied(_)
      | UnaryPermissionDesc::FlagIgnored(_)
      | UnaryPermissionDesc::PromptDenied(_) => true,
    })
  }

  pub fn revoke_all_granted(&mut self) {
    self.inner.retain(|v| match v {
      UnaryPermissionDesc::Granted(_) => false,
      UnaryPermissionDesc::FlagDenied(_)
      | UnaryPermissionDesc::FlagIgnored(_)
      | UnaryPermissionDesc::PromptDenied(_) => true,
    })
  }
}

#[derive(Debug, Eq, PartialEq)]
pub struct UnaryPermission<TAllowDesc: AllowDescriptor> {
  granted_global: bool,
  flag_denied_global: bool,
  flag_ignored_global: bool,
  prompt_denied_global: bool,
  /// Whether a grant was revoked. (Ende only; see [`Self::may_narrow`].)
  revoked: bool,
  descriptors: UnaryPermissionDescriptors<TAllowDesc>,
  prompt: bool,
}

impl<TAllowDesc: AllowDescriptor> Default for UnaryPermission<TAllowDesc> {
  fn default() -> Self {
    UnaryPermission {
      granted_global: Default::default(),
      flag_denied_global: Default::default(),
      flag_ignored_global: Default::default(),
      prompt_denied_global: Default::default(),
      revoked: Default::default(),
      descriptors: Default::default(),
      prompt: Default::default(),
    }
  }
}

impl<TAllowDesc: AllowDescriptor> Clone for UnaryPermission<TAllowDesc> {
  fn clone(&self) -> Self {
    Self {
      granted_global: self.granted_global,
      flag_denied_global: self.flag_denied_global,
      flag_ignored_global: self.flag_ignored_global,
      prompt_denied_global: self.prompt_denied_global,
      revoked: self.revoked,
      descriptors: self.descriptors.clone(),
      prompt: self.prompt,
    }
  }
}

impl<
  TAllowDesc: AllowDescriptor<DenyDesc = TDenyDesc>,
  TDenyDesc: DenyDescriptor,
> UnaryPermission<TAllowDesc>
{
  pub fn allow_all() -> Self {
    Self {
      granted_global: true,
      ..Default::default()
    }
  }

  pub fn is_allow_all(&self) -> bool {
    self.granted_global
      && !self.flag_denied_global
      && !self.prompt_denied_global
      && !self.flag_ignored_global
      && !self.descriptors.has_any_denied_or_ignored()
      && !has_broker()
  }

  /// Whether access may be narrower than what was granted: a deny or
  /// ignore flag or a refused prompt is set here, or a grant was revoked.
  fn may_narrow(&self) -> bool {
    self.flag_denied_global
      || self.flag_ignored_global
      || self.prompt_denied_global
      || self.revoked
      || self.descriptors.has_any_denied_or_ignored()
  }

  pub fn check_all_api(
    &mut self,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      TAllowDesc::QueryDesc::flag_name(),
      ()
    );
    self.check_desc(None, false, api_name)
  }

  fn check_desc(
    &mut self,
    desc: Option<&TAllowDesc::QueryDesc<'_>>,
    assert_non_partial: bool,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    let (result, prompted, is_allow_all) = self
      .query_desc(desc, AllowPartial::from(!assert_non_partial))
      .check(
        TAllowDesc::QueryDesc::flag_name(),
        api_name,
        || desc.map(|d| d.display_name().to_string()),
        || desc.map(|d| format_display_name(d.display_name()).into_owned()),
        self.prompt,
      );
    if prompted {
      if result.is_ok() {
        if is_allow_all {
          self.insert_granted(None);
        } else {
          self.insert_granted(desc);
        }
      } else {
        self.insert_prompt_denied(desc.map(|d| d.as_deny()));
      }
    }
    result
  }

  fn query_desc(
    &self,
    desc: Option<&TAllowDesc::QueryDesc<'_>>,
    allow_partial: AllowPartial,
  ) -> PermissionState {
    if let Some(state) =
      self.query_allowed_desc_for_exact_match(desc, allow_partial)
    {
      state
    } else if self.flag_ignored_global {
      PermissionState::Ignored
    } else if matches!(allow_partial, AllowPartial::TreatAsDenied)
      && self.is_partial_flag_denied(desc)
    {
      PermissionState::DeniedPartial
    } else if self.flag_denied_global
      || desc.is_none()
        && (self.prompt_denied_global || self.descriptors.has_prompt_denied())
    {
      PermissionState::Denied
    } else if self.granted_global {
      self.query_allowed_desc(desc, allow_partial)
    } else {
      PermissionState::Prompt
    }
  }

  fn query_allowed_desc_for_exact_match(
    &self,
    desc: Option<&TAllowDesc::QueryDesc<'_>>,
    allow_partial: AllowPartial,
  ) -> Option<PermissionState> {
    let desc = desc?;
    for item in self.descriptors.iter() {
      match item {
        UnaryPermissionDesc::Granted(v) => {
          if desc.matches_allow(v) {
            return Some(self.query_allowed_desc(Some(desc), allow_partial));
          }
        }
        UnaryPermissionDesc::FlagDenied(v) => {
          if desc.matches_deny(v) {
            return Some(PermissionState::Denied);
          }
        }
        UnaryPermissionDesc::FlagIgnored(v) => {
          if desc.matches_deny(v) {
            return Some(PermissionState::Ignored);
          }
        }
        UnaryPermissionDesc::PromptDenied(v) => {
          if desc.stronger_than_deny(v) {
            return Some(PermissionState::Denied);
          }
        }
      }
    }
    None
  }

  fn query_allowed_desc(
    &self,
    desc: Option<&TAllowDesc::QueryDesc<'_>>,
    allow_partial: AllowPartial,
  ) -> PermissionState {
    match allow_partial {
      AllowPartial::TreatAsGranted => PermissionState::Granted,
      AllowPartial::TreatAsDenied => {
        if self.is_partial_flag_denied(desc) {
          PermissionState::DeniedPartial
        } else {
          PermissionState::Granted
        }
      }
      AllowPartial::TreatAsPartialGranted => {
        if self.is_partial_flag_denied(desc) {
          PermissionState::GrantedPartial
        } else {
          PermissionState::Granted
        }
      }
    }
  }

  fn request_desc(
    &mut self,
    desc: Option<&TAllowDesc::QueryDesc<'_>>,
  ) -> PermissionState {
    let state = self.query_desc(desc, AllowPartial::TreatAsPartialGranted);
    if state == PermissionState::Granted {
      self.insert_granted(desc);
      return state;
    }
    if state != PermissionState::Prompt {
      return state;
    }
    if !self.prompt {
      return PermissionState::Denied;
    }
    let maybe_formatted_display_name =
      desc.map(|d| format_display_name(d.display_name()));
    let message = StringBuilder::<String>::build(|builder| {
      builder.append(TAllowDesc::QueryDesc::flag_name());
      builder.append(" access");
      if let Some(display_name) = &maybe_formatted_display_name {
        builder.append(" to ");
        builder.append(display_name)
      }
    })
    .unwrap();
    match permission_prompt(
      &message,
      TAllowDesc::QueryDesc::flag_name(),
      Some("Ende.permissions.request()"),
      true,
    ) {
      PromptResponse::Allow => {
        self.insert_granted(desc);
        PermissionState::Granted
      }
      PromptResponse::Deny => {
        self.insert_prompt_denied(desc.map(|d| d.as_deny()));
        PermissionState::Denied
      }
      PromptResponse::AllowAll => {
        self.insert_granted(None);
        PermissionState::Granted
      }
    }
  }

  fn revoke_desc(
    &mut self,
    desc: Option<&TAllowDesc::QueryDesc<'_>>,
  ) -> PermissionState {
    self.revoked = true;
    match desc {
      Some(desc) => {
        self.descriptors.revoke_granted(desc);
      }
      None => {
        self.granted_global = false;
        // Revoke global is a special case where the entire granted list is
        // cleared. It's inconsistent with the granular case where only
        // descriptors stronger than the revoked one are purged.
        self.descriptors.revoke_all_granted();
      }
    }
    self.query_desc(desc, AllowPartial::TreatAsPartialGranted)
  }

  fn is_partial_flag_denied(
    &self,
    query: Option<&TAllowDesc::QueryDesc<'_>>,
  ) -> bool {
    match query {
      None => {
        self.descriptors.has_flag_denied || self.descriptors.has_flag_ignored
      }
      Some(query) => self.descriptors.iter().any(|desc| match desc {
        UnaryPermissionDesc::FlagIgnored(v)
        | UnaryPermissionDesc::FlagDenied(v) => query.overlaps_deny(v),
        UnaryPermissionDesc::Granted(_)
        | UnaryPermissionDesc::PromptDenied(_) => false,
      }),
    }
  }

  fn insert_granted(
    &mut self,
    query: Option<&TAllowDesc::QueryDesc<'_>>,
  ) -> bool {
    let desc = match query.map(|q| q.as_allow()) {
      Some(Some(allow_desc)) => Some(allow_desc),
      Some(None) => {
        // the user was prompted for this descriptor in order to not
        // expose anything about the system to the program, but the
        // descriptor wasn't valid so no permission was raised
        return false;
      }
      None => None,
    };
    Self::list_insert(
      desc.map(UnaryPermissionDesc::Granted),
      &mut self.granted_global,
      &mut self.descriptors,
    );
    true
  }

  fn insert_prompt_denied(&mut self, desc: Option<TDenyDesc>) {
    Self::list_insert(
      desc.map(UnaryPermissionDesc::PromptDenied),
      &mut self.prompt_denied_global,
      &mut self.descriptors,
    );
  }

  fn list_insert(
    desc: Option<UnaryPermissionDesc<TAllowDesc>>,
    list_global: &mut bool,
    descriptors: &mut UnaryPermissionDescriptors<TAllowDesc>,
  ) {
    match desc {
      Some(desc) => {
        descriptors.insert(desc);
      }
      None => *list_global = true,
    }
  }

  fn create_child_permissions<E>(
    &mut self,
    flag: ChildUnaryPermissionArg,
    parse: impl Fn(&str) -> Result<Option<TAllowDesc>, E>,
  ) -> Result<UnaryPermission<TAllowDesc>, ChildPermissionError>
  where
    ChildPermissionError: From<E>,
  {
    let mut perms = Self::default();

    match flag {
      ChildUnaryPermissionArg::Inherit => {
        perms.clone_from(self);
      }
      ChildUnaryPermissionArg::Granted => {
        if self.check_all_api(None).is_err() {
          return Err(ChildPermissionError::Escalation);
        }
        perms.granted_global = true;
      }
      ChildUnaryPermissionArg::NotGranted => {}
      ChildUnaryPermissionArg::GrantedList(granted_list) => {
        for result in granted_list.iter().filter_map(|i| parse(i).transpose()) {
          let desc = result?;
          if TAllowDesc::QueryDesc::from_allow(&desc)
            .check_in_permission(self, None)
            .is_err()
          {
            return Err(ChildPermissionError::Escalation);
          }
          perms.descriptors.insert(UnaryPermissionDesc::Granted(desc));
        }
      }
    }
    perms.flag_denied_global = self.flag_denied_global;
    perms.prompt_denied_global = self.prompt_denied_global;
    perms.prompt = self.prompt;
    perms.flag_ignored_global = self.flag_ignored_global;
    for item in self.descriptors.iter() {
      match item {
        UnaryPermissionDesc::Granted(_) => {
          // ignore
        }
        UnaryPermissionDesc::FlagDenied(_)
        | UnaryPermissionDesc::FlagIgnored(_)
        | UnaryPermissionDesc::PromptDenied(_) => {
          perms.descriptors.insert(item.clone());
        }
      }
    }

    Ok(perms)
  }
}

#[derive(Clone, Debug)]
pub struct PathQueryDescriptor<'a> {
  path: Cow<'a, Path>,
  /// Lowercased on Windows for case-insensitive comparison; same as `path` on
  /// other platforms. Used by PartialEq, starts_with, etc.
  cmp_path: PathBuf,
  /// Custom requested display name when differs from resolved.
  requested: Option<String>,
  is_windows_device_path: bool,
  /// (Ende only.) Where the path really is, in comparison form, when it was
  /// resolved once for the operation it gates (see
  /// `own_check_open_with_requested`): rules then match this instead of
  /// resolving the path again, so the path matched is the path the
  /// operation gets. `None`: resolved on each match.
  real: Option<PathBuf>,
  /// (Ende only.) Whether `real` has only the folder resolved and the last
  /// component as written (`OpenAccessKind::is_leaf`): the path is then a
  /// link itself, where it lives.
  real_keeps_leaf: bool,
}

impl PartialEq for PathQueryDescriptor<'_> {
  fn eq(&self, other: &Self) -> bool {
    self.cmp_path == other.cmp_path
  }
}

impl Eq for PathQueryDescriptor<'_> {}

impl PartialEq<PathDescriptor> for PathQueryDescriptor<'_> {
  fn eq(&self, other: &PathDescriptor) -> bool {
    self.cmp_path == other.cmp_path
  }
}

/// Returns a normalized copy of the path for filesystem-aware comparison.
///
/// - Windows (NTFS): ASCII-lowercased for case-insensitive matching.
/// - macOS (APFS/HFS+): NFKD-normalized and Unicode-case-folded, because
///   APFS resolves Unicode-equivalent and case-differing paths to the same
///   inode (e.g. `ß`/`ss`, `ﬁ`/`fi`, NFC/NFD forms, upper/lower).
/// - Other platforms: returns a clone (case-sensitive, no normalization).
#[inline]
#[cfg(windows)]
fn comparison_path(path: &Path) -> PathBuf {
  PathBuf::from(path.to_string_lossy().to_ascii_lowercase())
}

#[inline]
#[cfg(target_os = "macos")]
fn comparison_path(path: &Path) -> PathBuf {
  use unicode_normalization::UnicodeNormalization;
  // NFKD handles canonical decomposition (NFC->NFD) and compatibility
  // decomposition (ligatures like fi->fi). Uppercase then lowercase
  // approximates Unicode case folding (maps ss->SS->ss, etc.).
  let s = path.to_string_lossy();
  let normalized: String = s.nfkd().collect();
  PathBuf::from(normalized.to_uppercase().to_lowercase())
}

#[inline]
#[cfg(not(any(windows, target_os = "macos")))]
fn comparison_path(path: &Path) -> PathBuf {
  path.to_path_buf()
}

/// `path` with symlinks resolved, in comparison form, for matching deny
/// rules: the longest existing ancestor is canonicalized and the rest
/// appended. `None` for a Windows device path or when nothing resolves.
///
/// Allow and deny rules match paths as written, so without this a symlink
/// on either side got around a deny rule: `--deny-read=link` didn't cover
/// `real/x` when `link` points at `real`, and a rule given through a
/// symlinked directory (macOS `/var` vs `/private/var`) didn't cover the
/// same file reached through the current directory, which the OS reports
/// resolved. Upstream Deno has the same gap; Ende diverges on purpose.
fn real_comparison_path(
  path: &Path,
  is_windows_device_path: bool,
) -> Option<PathBuf> {
  if is_windows_device_path {
    return None;
  }
  let mut existing = path;
  let mut rest = Vec::new();
  loop {
    #[allow(clippy::disallowed_methods, reason = "deny rules match real paths")]
    if let Ok(real) = std::fs::canonicalize(existing) {
      let real = rest
        .iter()
        .rev()
        .fold(real, |path: PathBuf, part| path.join(part));
      return Some(comparison_path(&strip_verbatim_prefix(Cow::Owned(real))));
    }
    rest.push(existing.file_name()?.to_os_string());
    existing = existing.parent()?;
  }
}

/// `path` with its folder resolved and its last component as written, in
/// comparison form: where a link at `path` lives. `None` for a path
/// without a last component, or when nothing resolves. (Ende only.)
fn leaf_comparison_path(path: &Path) -> Option<PathBuf> {
  let (parent, leaf) = (path.parent()?, path.file_name()?);
  Some(
    real_comparison_path(parent, false)?.join(comparison_path(Path::new(leaf))),
  )
}

/// (Ende only.) A local import's path, as imported and where it really is,
/// resolved once for the read its check gates (see
/// [`PermissionsContainer::check_file_import`]).
#[derive(Clone, Copy)]
struct ResolvedImport<'a> {
  as_imported: &'a PathQueryDescriptor<'a>,
  real: &'a Path,
}

impl<'a> ResolvedImport<'a> {
  /// The path as imported, for `read`'s rules to match: those that ask
  /// where it really is (a rule denying or ignoring reads, or a grant on a
  /// labelled thread) get the path resolved, rather than resolving it again.
  /// Making that comparison form is skipped where no rule would ask.
  fn descriptor(
    &self,
    read: &UnaryPermission<ReadDescriptor>,
  ) -> PathQueryDescriptor<'a> {
    let mut desc = self.as_imported.clone();
    if read.descriptors.has_any_denied_or_ignored()
      || current_thread_label().is_some()
    {
      desc.real = Some(comparison_path(&strip_verbatim_prefix(Cow::Borrowed(
        self.real,
      ))));
    }
    desc
  }
}

/// What [`walk_grant`] found. (Ende only.)
#[derive(Debug, PartialEq, Eq)]
enum GrantWalk {
  /// Where the grant leads, as [`real_comparison_path`] resolves a path
  /// (before its comparison form): `resolved`, the longest part of it that
  /// resolves, holding no link as walked, then `rest`, the part it couldn't
  /// follow, as written (empty if it followed all; else it starts with the
  /// name not found, or the link whose target wasn't). No link on the way
  /// climbs.
  Leads { resolved: PathBuf, rest: PathBuf },
  /// The first link on the way whose target as stored has a `..`
  /// component, with that target; `None` past 40 links (fails closed).
  Climbs(Option<(PathBuf, PathBuf)>),
  /// A link on the way whose target can't be read (fails closed).
  Unreadable(PathBuf),
}

/// Follows `path` (absolute, normalized) link by link as the OS follows
/// it, reading each link once, and tells where it leads or that a link on
/// the way climbs with `..` (see [`GrantWalk`]). (Ende only.) An
/// extension's or a sandbox's grant that follows such a link gives it
/// nothing (user decision 2026-12-04): where `..` leads depends on whether
/// the folder before it is a link, and every folder its grants may write
/// could be made one (a link moved there, or a dangling link's target made
/// a folder), so it could lead anywhere. Checked each time the grant is
/// used, so a link the app points there later counts.
///
/// A link that doesn't resolve (dangling, or through a file) isn't
/// followed: the rest of the path is joined as written from the folder
/// holding it, as `canonicalize` of the longest resolving part does. Its
/// target is still read, so one that climbs counts. A link whose target
/// can't be read gives nothing: the OS may follow it all the same.
///
/// Windows: a junction is such a link (std's `is_symlink` counts one), its
/// target an absolute path. A drive or share prefix and a root aren't
/// looked at as links: `C:` alone names the drive's current folder.
#[allow(clippy::disallowed_methods, reason = "where a grant leads")]
fn walk_grant(path: &Path) -> GrantWalk {
  let parts = |path: &Path| {
    path
      .components()
      .rev()
      .map(|part| part.as_os_str().to_os_string())
      .collect::<Vec<_>>()
  };
  let written = path
    .components()
    .map(|part| part.as_os_str().to_os_string())
    .collect::<Vec<_>>();
  let mut resolved = PathBuf::new();
  let mut links = 0;
  for (index, part) in written.iter().enumerate() {
    // This written part, its links followed from `resolved`, which holds
    // no link: a `..` there is the folder's own parent.
    let mut current = resolved.clone();
    let mut pending = vec![part.clone()];
    let mut found = true;
    while let Some(part) = pending.pop() {
      if part == "." {
        continue;
      }
      if part == ".." {
        current.pop();
        continue;
      }
      current.push(&part);
      if !matches!(
        Path::new(&part).components().next(),
        Some(std::path::Component::Normal(_))
      ) {
        continue;
      }
      let Ok(metadata) = std::fs::symlink_metadata(&current) else {
        found = false;
        break;
      };
      if !metadata.is_symlink() {
        continue;
      }
      let Ok(target) = std::fs::read_link(&current) else {
        return GrantWalk::Unreadable(current);
      };
      if target
        .components()
        .any(|part| part == std::path::Component::ParentDir)
      {
        return GrantWalk::Climbs(Some((current, target)));
      }
      links += 1;
      if links > 40 {
        return GrantWalk::Climbs(None);
      }
      current.pop();
      pending.extend(parts(&target));
    }
    if !found {
      let rest = written[index..]
        .iter()
        .fold(PathBuf::new(), |path, part| path.join(part));
      return GrantWalk::Leads { resolved, rest };
    }
    resolved = current;
  }
  GrantWalk::Leads {
    resolved,
    rest: PathBuf::new(),
  }
}

/// Where a grant walked to (see [`GrantWalk::Leads`]: `resolved`, then
/// `rest` as written), in the form its resolution in `real_path_also` has.
/// (Ende only.) Windows: `canonicalize` spells a path its own way (long
/// names for short 8.3 ones, the share or folder behind a mapped or subst
/// drive, letter case), so `resolved`, which holds no link as walked, is
/// resolved too; `rest` never is: it may start with a link the walk
/// couldn't follow, which Windows may follow all the same. That is a
/// second resolution of `resolved`: a folder on it made a link in between
/// would be followed, but a sandbox or extension can't put a link to a
/// folder anywhere (it can't make links, nor move one to a folder), and a
/// link to a file it may move there leads inside its grants.
fn walked_form(resolved: &Path, rest: &Path) -> Option<PathBuf> {
  let base = if cfg!(windows) {
    real_comparison_path(resolved, false)?
  } else {
    comparison_path(resolved)
  };
  Some(rest.components().fold(base, |path, part| {
    path.join(comparison_path(Path::new(part.as_os_str())))
  }))
}

/// Tests: what runs between a grant's resolution and its walk in
/// `real_path_also`, for the grant given (see
/// [`set_between_grant_resolutions`]).
#[cfg(test)]
#[allow(clippy::type_complexity, reason = "a test hook")]
static BETWEEN_GRANT_RESOLUTIONS: std::sync::Mutex<
  Option<(PathBuf, Box<dyn FnOnce() + Send>)>,
> = std::sync::Mutex::new(None);

/// Tests: runs `hook` between the next resolution of the grant `grant`
/// and its walk.
#[cfg(all(test, any(unix, windows)))]
fn set_between_grant_resolutions(
  grant: PathBuf,
  hook: Box<dyn FnOnce() + Send>,
) {
  *BETWEEN_GRANT_RESOLUTIONS.lock().unwrap() = Some((grant, hook));
}

/// Tests: see [`set_between_grant_resolutions`].
#[cfg(test)]
fn between_grant_resolutions(grant: &Path) {
  let hook = {
    let mut hook = BETWEEN_GRANT_RESOLUTIONS.lock().unwrap();
    match hook.take() {
      Some((at, hook)) if at == grant => Some(hook),
      other => {
        *hook = other;
        None
      }
    }
  };
  if let Some(hook) = hook {
    hook();
  }
}

/// `path` (absolute) with every symlink on it followed by reading the link,
/// so a link whose target doesn't exist (yet), which `canonicalize` can't
/// resolve, still counts as its target. Past the target's first missing
/// component, the rest is joined as written. `None` after 40 links.
#[allow(clippy::disallowed_methods, reason = "deny rules match real paths")]
fn follow_links(path: &Path) -> Option<PathBuf> {
  let parts = |path: &Path| {
    path
      .components()
      .rev()
      .map(|part| part.as_os_str().to_os_string())
      .collect::<Vec<_>>()
  };
  let mut pending = parts(path);
  let mut current = PathBuf::new();
  let mut missing = false;
  let mut links = 0;
  while let Some(part) = pending.pop() {
    if part == "." {
      continue;
    }
    if part == ".." {
      current.pop();
      continue;
    }
    current.push(&part);
    if missing {
      continue;
    }
    match std::fs::symlink_metadata(&current) {
      Ok(meta) if meta.is_symlink() => {
        links += 1;
        if links > 40 {
          return None;
        }
        let target = std::fs::read_link(&current).ok()?;
        current.pop();
        pending.extend(parts(&target));
      }
      Ok(_) => {}
      Err(_) => missing = true,
    }
  }
  Some(current)
}

/// (Ende only.) The folder whose files a program may import, as code or
/// data, without read access: the folder of the workspace's `ende.json`,
/// else the main module's. Held with symlinks resolved, in comparison form,
/// so `..`, links and letter case (macOS, Windows) don't get around it. It
/// may be empty: then every local import needs read access.
#[derive(Clone, Debug, Default)]
pub struct ProjectFolder {
  /// The folder as given, for messages, and as compared.
  folder: Option<(PathBuf, PathBuf)>,
  /// The home folder, as compared: no project folder can hold it.
  home: Option<PathBuf>,
  /// Whether the program is lint plugins, which can't be given read access
  /// (messages don't suggest `--allow-read`) and import local files only as
  /// code (see `lint_plugin_code_error`).
  lint_plugins: bool,
}

impl ProjectFolder {
  /// Empty when `dir` is the file system root, `home` or a folder holding
  /// `home`.
  pub fn new(dir: &Path, home: Option<&Path>) -> Self {
    let home = home.and_then(|home| real_comparison_path(home, false));
    let folder = real_comparison_path(dir, false).filter(|real| {
      real.parent().is_some()
        && !home.as_ref().is_some_and(|home| home.starts_with(real))
    });
    Self {
      folder: folder.map(|real| (dir.to_path_buf(), real)),
      home,
      lint_plugins: false,
    }
  }

  /// For lint plugins, which can't be given read access: messages say to
  /// move the file instead of suggesting `--allow-read`, and local imports
  /// must be code by extension (see `lint_plugin_code_error`).
  pub fn for_lint_plugins(mut self) -> Self {
    self.lint_plugins = true;
    self
  }

  /// For lint plugins, why a local code import of `path` is refused before
  /// the file is read: neither it nor the file it links to has a code
  /// extension, so parsing it could quote a line of it (a checkout's
  /// `.git/config`, `.env` or `.netrc`) in a syntax error. CommonJS isn't
  /// supported, so `.cjs` and `.cts` aren't code here. `None` when allowed,
  /// or when this isn't for lint plugins.
  pub fn lint_plugin_code_error(&self, path: &Path) -> Option<String> {
    fn is_code(path: &Path) -> bool {
      path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
          ["ts", "tsx", "mts", "js", "jsx", "mjs"]
            .iter()
            .any(|code| ext.eq_ignore_ascii_case(code))
        })
    }
    if !self.lint_plugins {
      return None;
    }
    #[allow(clippy::disallowed_methods, reason = "checks the linked file")]
    let real = std::fs::canonicalize(path).ok();
    if is_code(path) && real.as_deref().is_none_or(is_code) {
      return None;
    }
    Some(format!(
      "Lint plugins can't import local files as data, nor as code unless \
       the extension says so: \"{}\" isn't a .ts, .tsx, .mts, .js, .jsx or \
       .mjs file. Lint plugins have no read access; they get the file's text \
       and AST from the linter.",
      path.display()
    ))
  }

  /// The folder, as given; `None` when there is none.
  pub fn path(&self) -> Option<&Path> {
    self.folder.as_ref().map(|(shown, _)| shown.as_path())
  }

  /// Why importing `path` needs read access: it is outside the project.
  /// `how` says how it is imported (`is imported as text`). For a permission
  /// error's message.
  pub fn outside_message(&self, path: &Path, how: &str) -> String {
    let hint = if self.could_hold(path) {
      ", or put an ende.json in a folder that holds both"
    } else {
      ""
    };
    let path = path.display();
    if self.lint_plugins {
      return match self.path() {
        Some(dir) => format!(
          "Requires read access to \"{path}\", which {how} from outside the \
           project folder \"{}\", and lint plugins have no read access. Move \
           it into the project folder{hint}",
          dir.display()
        ),
        None => format!(
          "Requires read access to \"{path}\", which {how} while there is no \
           project folder (the root and home folders don't count), and lint \
           plugins have no read access. Lint from a folder with an ende.json"
        ),
      };
    }
    match self.path() {
      Some(dir) => format!(
        "Requires read access to \"{path}\", which {how} from outside the \
         project folder \"{}\". Run again with --allow-read={path}{hint}",
        dir.display()
      ),
      None => format!(
        "Requires read access to \"{path}\", which {how} while there is no \
         project folder (the root and home folders don't count). Run again \
         with --allow-read={path}"
      ),
    }
  }

  /// Whether a project folder could hold both this one and `path`: their
  /// common ancestor isn't the root, the home folder or a folder holding it.
  fn could_hold(&self, path: &Path) -> bool {
    let (Some((_, folder)), Some(path)) =
      (&self.folder, real_comparison_path(path, false))
    else {
      return false;
    };
    let common = folder
      .components()
      .zip(path.components())
      .take_while(|(a, b)| a == b)
      .map(|(a, _)| a)
      .collect::<PathBuf>();
    common.parent().is_some()
      && !self
        .home
        .as_ref()
        .is_some_and(|home| home.starts_with(&common))
  }

  /// Whether the file at `path`, symlinks resolved, is in this folder.
  pub fn contains(&self, path: &Path) -> bool {
    let Some((_, folder)) = &self.folder else {
      return false;
    };
    real_comparison_path(path, false)
      .is_some_and(|path| path.starts_with(folder))
  }

  /// As [`Self::contains`] for `real`, a path already resolved (by
  /// [`PermissionsContainer::check_file_import`]): not resolved again.
  pub fn contains_resolved(&self, real: &Path) -> bool {
    let Some((_, folder)) = &self.folder else {
      return false;
    };
    comparison_path(&strip_verbatim_prefix(Cow::Borrowed(real)))
      .starts_with(folder)
  }
}

/// On Windows, strips a `\\?\` verbatim (extended-length) prefix from a path
/// when it can be losslessly represented without it, so that the permission
/// system treats `\\?\C:\foo` and `C:\foo` as the same path. The two forms
/// refer to the same file, so a grant for one must apply to the other (see
/// denoland/deno#18597).
///
/// `dunce::simplified` only strips the prefix when it is actually safe to do
/// so: it leaves verbatim paths that contain `.`/`..` components (taken
/// literally in verbatim mode), reserved device names (e.g. `CON`), or that
/// are too long to be expressed as a regular path, because those forms are
/// *not* equivalent to their stripped counterparts.
#[cfg(windows)]
#[inline]
fn strip_verbatim_prefix(path: Cow<'_, Path>) -> Cow<'_, Path> {
  let simplified = dunce::simplified(path.as_ref());
  if simplified.as_os_str().len() == path.as_os_str().len() {
    path
  } else {
    Cow::Owned(simplified.to_path_buf())
  }
}

#[cfg(not(windows))]
#[inline]
fn strip_verbatim_prefix(path: Cow<'_, Path>) -> Cow<'_, Path> {
  path
}

impl PathQueryDescriptor<'_> {
  /// Whether an allow entry for `base` grants this path: it is inside
  /// `base` as written and, on a labelled thread (an extension's or a
  /// sandbox's), also with symlinks resolved on both sides. Their code may
  /// ship a symlink out of the folder they are granted, so the path as
  /// written isn't enough there. (Ende only; other threads keep upstream's
  /// as-written allow semantics.)
  fn is_within_allow(&self, base: &PathDescriptor) -> bool {
    self.starts_with(base)
      && self.real_path_also(base, |path, base| path.starts_with(base))
  }

  /// As [`Self::is_within_allow`], for an allow entry naming this exact
  /// path (`--allow-run=/path/to/bin`).
  fn is_allowed_exactly(&self, base: &PathDescriptor) -> bool {
    self == base && self.real_path_also(base, |path, base| path == base)
  }

  /// On a labelled thread, whether `matches` holds for the real paths too;
  /// a path whose real location can't be told is not allowed there.
  ///
  /// (Ende only.) For an op on a path's last component itself (a leaf
  /// kind: remove, rename, mkdir…), whose real path is where a link there
  /// lives, a grant also holds it where the grant's own last component
  /// lives: a grant naming a link covers the link itself, as written.
  fn real_path_also(
    &self,
    base: &PathDescriptor,
    matches: impl Fn(&Path, &Path) -> bool,
  ) -> bool {
    if current_thread_label().is_none() {
      return true;
    }
    // A Windows device path has no real path, so it never holds one here;
    // nor is it walked (opening a pipe connects to it).
    if base.is_windows_device_path {
      return false;
    }
    let Some(path) = self.real_path() else {
      return false;
    };
    let real_base = real_comparison_path(&base.path, false);
    // (Ende only.) A grant that follows a symlink whose target climbs with
    // `..` gives nothing here (see [`walk_grant`]). Only a grant that
    // resolves elsewhere than as written, or names a link, is walked.
    #[allow(clippy::disallowed_methods, reason = "where a grant leads")]
    let follows_links = real_base.as_ref() != Some(&base.cmp_path)
      || std::fs::symlink_metadata(&base.path).is_ok_and(|m| m.is_symlink());
    if follows_links {
      #[cfg(test)]
      between_grant_resolutions(&base.path);
      match walk_grant(&base.path) {
        GrantWalk::Climbs(_) | GrantWalk::Unreadable(_) => {
          CLIMBING_GRANTS.with(|grants| {
            let mut grants = grants.borrow_mut();
            if !grants.contains(&base.path) {
              grants.push(base.path.clone());
            }
          });
          return false;
        }
        // Only the walk saw whether the links climb, so the grant must
        // lead where the walk led: it may have changed since it resolved.
        GrantWalk::Leads { resolved, rest }
          if real_base != walked_form(&resolved, &rest) =>
        {
          return false;
        }
        GrantWalk::Leads { .. } => {}
      }
    }
    real_base.is_some_and(|base| matches(&path, &base))
      || (self.real_keeps_leaf
        && !base.is_windows_device_path
        && leaf_comparison_path(&base.path)
          .is_some_and(|base| matches(&path, &base)))
  }

  /// Where this path really is, in comparison form: as resolved for the
  /// operation it gates, else resolved now.
  fn real_path(&self) -> Option<Cow<'_, Path>> {
    match &self.real {
      Some(real) => Some(Cow::Borrowed(real)),
      None => real_comparison_path(&self.path, self.is_windows_device_path)
        .map(Cow::Owned),
    }
  }

  /// Whether this path is inside `deny` (or is it). See
  /// [`Self::matches_deny_forms`].
  fn is_within_deny(&self, deny: &PathDescriptor) -> bool {
    self.matches_deny_forms(deny, true, |path, deny| path.starts_with(deny))
  }

  /// Whether `deny` is inside this path (or is it): what a recursive
  /// operation on this path would reach. See [`Self::matches_deny_forms`].
  fn holds_deny(&self, deny: &PathDescriptor) -> bool {
    self.matches_deny_forms(deny, false, |path, deny| deny.starts_with(path))
  }

  /// Whether `matches(path, deny)` holds for this path as written or where
  /// it really is, against the rule as written, where it pointed when the
  /// rule was given, or where it points now. A rule naming a symlink keeps
  /// covering the link's target after the link is deleted or re-pointed,
  /// as the labelled write guard does (Ende only; see
  /// [`real_comparison_path`]).
  ///
  /// `within`: `matches` holds only for a path that is the rule's form or
  /// inside it, so only for a path holding the rule's last component.
  fn matches_deny_forms(
    &self,
    deny: &PathDescriptor,
    within: bool,
    matches: impl Fn(&Path, &Path) -> bool,
  ) -> bool {
    if matches(&self.cmp_path, &deny.cmp_path) {
      return true;
    }
    let real = self.real_path();
    let paths =
      || std::iter::once(self.cmp_path.as_path()).chain(real.as_deref());
    let matches_any = |deny: &Path| paths().any(|path| matches(path, deny));
    if deny.real_at_start.as_deref().is_some_and(matches_any) {
      return true;
    }
    if real_comparison_path(&deny.path, deny.is_windows_device_path)
      .is_some_and(|deny| matches_any(&deny))
    {
      return true;
    }
    // (Ende only.) A link itself, where it lives (lstat, readLink, remove,
    // rename…), also
    // matches a rule naming that link through any alias of its folder: as
    // written, as given, and where the rule's folder is now.
    if !self.real_keeps_leaf {
      return false;
    }
    if real
      .as_deref()
      .is_some_and(|real| matches(real, &deny.cmp_path))
      || deny.leaf_at_start.as_deref().is_some_and(matches_any)
    {
      return true;
    }
    // Resolving the rule's folder now is skipped where its form can't
    // match: a path inside it (or it) holds its last component, in the
    // same comparison form.
    let holds_leaf = || {
      deny.cmp_path.file_name().is_some_and(|leaf| {
        paths()
          .any(|path| path.components().any(|part| part.as_os_str() == leaf))
      })
    };
    !deny.is_windows_device_path
      && (!within || holds_leaf())
      && leaf_comparison_path(&deny.path).is_some_and(|deny| matches_any(&deny))
  }
}

impl<'a> PathQueryDescriptor<'a> {
  pub fn new(
    sys: &impl sys_traits::EnvCurrentDir,
    path: Cow<'a, Path>,
  ) -> Result<Self, PathResolveError> {
    let path_bytes = path.as_os_str().as_encoded_bytes();
    if path_bytes.is_empty() {
      return Err(PathResolveError::EmptyPath);
    }
    let path = strip_verbatim_prefix(path);
    let path_bytes = path.as_os_str().as_encoded_bytes();
    let is_windows_device_path = cfg!(windows)
      && path_bytes.starts_with(br"\\.\")
      && !path_bytes.contains(&b':');
    let (path, requested) = if is_windows_device_path {
      // On Windows, normalize_path doesn't work with device-prefix-style
      // paths. We pass these through.
      (path, None)
    } else if path.is_absolute() {
      (normalize_path(path), None)
    } else {
      let cwd = sys
        .env_current_dir()
        .map_err(PathResolveError::CwdResolve)?;
      (
        normalize_path(Cow::Owned(cwd.join(path.as_ref()))),
        Some(path.to_string_lossy().into_owned()),
      )
    };
    let cmp_path = comparison_path(&path);
    Ok(Self {
      path,
      cmp_path,
      requested,
      is_windows_device_path,
      real: None,
      real_keeps_leaf: false,
    })
  }

  /// (Ende only.) As [`Self::new`], for the path an op was asked for: on
  /// Windows an absolute path whose normalised form reads differently
  /// (`/` made `\`, `.` and `..` resolved) keeps the form it was written
  /// in for display, as a relative path does, so op errors name the path
  /// as the program passed it. Rules still match the normalised path. A
  /// verbatim (`\\?\`) path or a device path is displayed (and, for
  /// chdir, asked for) as before. Unix is unchanged.
  pub fn new_as_written(
    sys: &impl sys_traits::EnvCurrentDir,
    path: Cow<'a, Path>,
  ) -> Result<Self, PathResolveError> {
    #[cfg(windows)]
    let written = (path.is_absolute()
      && !path.as_os_str().as_encoded_bytes().starts_with(br"\\?\"))
    .then(|| path.to_string_lossy().into_owned());
    let query = Self::new(sys, path)?;
    #[cfg(windows)]
    if let Some(written) = written
      && query.requested.is_none()
      && !query.is_windows_device_path
      && query.path.as_os_str() != OsStr::new(&written)
    {
      return Ok(query.with_requested(written));
    }
    Ok(query)
  }

  pub fn new_known_absolute(path: Cow<'a, Path>) -> Self {
    let path = strip_verbatim_prefix(path);
    let path_bytes = path.as_os_str().as_encoded_bytes();
    let is_windows_device_path = cfg!(windows)
      && path_bytes.starts_with(br"\\.\")
      && !path_bytes.contains(&b':');
    let path = if is_windows_device_path {
      // On Windows, normalize_path doesn't work with device-prefix-style
      // paths. We pass these through.
      path
    } else {
      normalize_path(path)
    };
    let cmp_path = comparison_path(&path);
    Self {
      path,
      cmp_path,
      requested: None,
      is_windows_device_path,
      real: None,
      real_keeps_leaf: false,
    }
  }

  pub fn with_requested(self, requested: String) -> Self {
    Self {
      requested: Some(requested),
      ..self
    }
  }

  pub fn starts_with(&self, base: &PathDescriptor) -> bool {
    self.cmp_path.starts_with(&base.cmp_path)
  }

  pub fn display_name(&self) -> Cow<'_, str> {
    match &self.requested {
      Some(requested) => Cow::Borrowed(requested.as_str()),
      None => self.path.to_string_lossy(),
    }
  }

  pub fn as_descriptor(&self) -> PathDescriptor {
    PathDescriptor {
      path: self.path.to_path_buf(),
      cmp_path: self.cmp_path.clone(),
      requested: self.requested.clone(),
      is_windows_device_path: self.is_windows_device_path,
      real_at_start: self.real.clone(),
      leaf_at_start: None,
    }
  }

  pub fn into_descriptor(self) -> PathDescriptor {
    PathDescriptor {
      path: self.path.into_owned(),
      cmp_path: self.cmp_path,
      requested: self.requested,
      is_windows_device_path: self.is_windows_device_path,
      real_at_start: self.real,
      leaf_at_start: None,
    }
  }

  pub fn into_ffi(self) -> FfiQueryDescriptor<'a> {
    FfiQueryDescriptor(self)
  }

  pub fn into_read(self) -> ReadQueryDescriptor<'a> {
    ReadQueryDescriptor(self)
  }

  pub fn into_write(self) -> WriteQueryDescriptor<'a> {
    WriteQueryDescriptor(self)
  }
}

#[derive(Clone, Debug)]
pub struct ReadQueryDescriptor<'a>(pub PathQueryDescriptor<'a>);

impl QueryDescriptor for ReadQueryDescriptor<'_> {
  type AllowDesc = ReadDescriptor;
  type DenyDesc = ReadDescriptor;

  fn flag_name() -> &'static str {
    "read"
  }

  fn display_name(&self) -> Cow<'_, str> {
    self.0.display_name()
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    allow.0.as_query_descriptor().into_read()
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    Some(self.0.as_descriptor().into_read())
  }

  fn as_deny(&self) -> Self::DenyDesc {
    self.0.as_descriptor().into_read()
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), true, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    self.0.is_within_allow(&other.0)
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.is_within_deny(&other.0)
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    self.matches_allow(other)
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.holds_deny(&other.0)
  }

  fn overlaps_deny(&self, other: &Self::DenyDesc) -> bool {
    self.stronger_than_deny(other)
  }
}

#[derive(Clone, Debug)]
pub struct PathDescriptor {
  path: PathBuf,
  /// Lowercased on Windows for case-insensitive comparison; same as `path` on
  /// other platforms. Used by PartialEq, Hash, starts_with, cmp_*.
  cmp_path: PathBuf,
  /// Custom requested display name when differs from resolved.
  requested: Option<String>,
  is_windows_device_path: bool,
  /// (Ende only.) Where the path really was, in comparison form, when the
  /// rule was given: a deny rule naming a symlink keeps covering its target
  /// after the link is deleted or re-pointed (see
  /// [`PathQueryDescriptor::matches_deny_forms`]).
  real_at_start: Option<PathBuf>,
  /// (Ende only.) Where the path was when the rule was given with only its
  /// folder resolved, its last component as written: where a link the rule
  /// names lives (see [`leaf_comparison_path`]).
  leaf_at_start: Option<PathBuf>,
}

impl PartialEq for PathDescriptor {
  fn eq(&self, other: &Self) -> bool {
    self.cmp_path == other.cmp_path
  }
}

impl Eq for PathDescriptor {}

impl Hash for PathDescriptor {
  fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
    self.cmp_path.hash(state);
  }
}

impl PathDescriptor {
  pub fn new(
    sys: &impl sys_traits::EnvCurrentDir,
    path: Cow<'_, Path>,
  ) -> Result<Self, PathResolveError> {
    PathQueryDescriptor::new(sys, path).map(|p| p.into_descriptor())
  }

  pub fn new_known_cwd(path: Cow<'_, Path>, cwd: &Path) -> Self {
    let path = strip_verbatim_prefix(path);
    let path_bytes = path.as_os_str().as_encoded_bytes();
    let is_windows_device_path = cfg!(windows)
      && path_bytes.starts_with(br"\\.\")
      && !path_bytes.contains(&b':');
    let (path, display) = if is_windows_device_path {
      // On Windows, normalize_path doesn't work with device-prefix-style
      // paths. We pass these through.
      (path, None)
    } else if path.is_absolute() {
      (normalize_path(path), None)
    } else {
      (
        normalize_path(Cow::Owned(cwd.join(path.as_ref()))),
        Some(path.to_string_lossy().into_owned()),
      )
    };
    let cmp_path = comparison_path(&path);
    Self {
      path: path.into_owned(),
      cmp_path,
      requested: display,
      is_windows_device_path,
      real_at_start: None,
      leaf_at_start: None,
    }
  }

  /// Records where the path really is now (see `real_at_start`), for a
  /// deny or ignore rule. A symlink whose target doesn't exist yet counts
  /// as its target.
  fn with_real_at_start(mut self) -> Self {
    if !self.is_windows_device_path {
      self.real_at_start = follow_links(&self.path)
        .and_then(|path| real_comparison_path(&path, false))
        .or_else(|| real_comparison_path(&self.path, false));
      self.leaf_at_start = leaf_comparison_path(&self.path);
    }
    self
  }

  pub fn new_known_absolute(path: Cow<'_, Path>) -> Self {
    PathQueryDescriptor::new_known_absolute(path).into_descriptor()
  }

  pub fn starts_with(&self, base: &PathQueryDescriptor) -> bool {
    self.cmp_path.starts_with(&base.cmp_path)
  }

  pub fn display_name(&self) -> Cow<'_, str> {
    match &self.requested {
      Some(requested) => Cow::Borrowed(requested.as_str()),
      None => self.path.to_string_lossy(),
    }
  }

  pub fn as_query_descriptor(&self) -> PathQueryDescriptor<'static> {
    PathQueryDescriptor {
      path: Cow::Owned(self.path.clone()),
      cmp_path: self.cmp_path.clone(),
      requested: self.requested.clone(),
      is_windows_device_path: self.is_windows_device_path,
      real: None,
      real_keeps_leaf: false,
    }
  }

  pub fn into_ffi(self) -> FfiDescriptor {
    FfiDescriptor(self)
  }

  pub fn into_read(self) -> ReadDescriptor {
    ReadDescriptor(self)
  }

  pub fn into_write(self) -> WriteDescriptor {
    WriteDescriptor(self)
  }

  pub fn into_path_buf(self) -> PathBuf {
    self.path
  }

  fn cmp_allow_allow(&self, other: &PathDescriptor) -> Ordering {
    if self.cmp_path == other.cmp_path {
      Ordering::Equal
    } else if other.cmp_path.starts_with(&self.cmp_path) {
      Ordering::Greater
    } else if self.cmp_path.starts_with(&other.cmp_path) {
      Ordering::Less
    } else {
      self.cmp_path.cmp(&other.cmp_path)
    }
  }

  fn cmp_allow_deny(&self, other: &PathDescriptor) -> Ordering {
    if other.cmp_path.starts_with(&self.cmp_path) {
      Ordering::Greater
    } else if self.cmp_path.starts_with(&other.cmp_path) {
      Ordering::Less
    } else {
      Ordering::Greater
    }
  }

  fn cmp_deny_deny(&self, other: &PathDescriptor) -> Ordering {
    self.cmp_allow_allow(other)
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct ReadDescriptor(pub PathDescriptor);

impl AllowDescriptor for ReadDescriptor {
  type QueryDesc<'a> = ReadQueryDescriptor<'a>;
  type DenyDesc = ReadDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    self.0.cmp_allow_allow(&other.0)
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    self.0.cmp_allow_deny(&other.0)
  }
}

impl DenyDescriptor for ReadDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    self.0.cmp_deny_deny(&other.0)
  }
}

#[derive(Clone, Debug)]
pub struct WriteQueryDescriptor<'a>(pub PathQueryDescriptor<'a>);

impl QueryDescriptor for WriteQueryDescriptor<'_> {
  type AllowDesc = WriteDescriptor;
  type DenyDesc = WriteDescriptor;

  fn flag_name() -> &'static str {
    "write"
  }

  fn display_name(&self) -> Cow<'_, str> {
    self.0.display_name()
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    WriteQueryDescriptor(allow.0.as_query_descriptor())
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    Some(WriteDescriptor(self.0.as_descriptor()))
  }

  fn as_deny(&self) -> Self::DenyDesc {
    WriteDescriptor(self.0.as_descriptor())
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), true, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    self.0.is_within_allow(&other.0)
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.is_within_deny(&other.0)
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    self.matches_allow(other)
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.holds_deny(&other.0)
  }

  fn overlaps_deny(&self, other: &Self::DenyDesc) -> bool {
    self.stronger_than_deny(other)
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct WriteDescriptor(pub PathDescriptor);

impl AllowDescriptor for WriteDescriptor {
  type QueryDesc<'a> = WriteQueryDescriptor<'a>;
  type DenyDesc = WriteDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    self.0.cmp_allow_allow(&other.0)
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    self.0.cmp_allow_deny(&other.0)
  }
}

impl DenyDescriptor for WriteDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    self.0.cmp_deny_deny(&other.0)
  }
}

#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub enum SubdomainWildcards {
  Enabled,
  #[default]
  Disabled,
}

/// Normalize IPv4-mapped IPv6 addresses (e.g. `::ffff:127.0.0.1`) to
/// their IPv4 equivalent so that permission checks treat them identically
/// to the bare IPv4 form.
fn normalize_ip(ip: IpAddr) -> IpAddr {
  match ip {
    IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
      Some(v4) => IpAddr::V4(v4),
      None => IpAddr::V6(v6),
    },
    ip => ip,
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug, PartialOrd, Ord)]
pub enum Host {
  Fqdn(FQDN),
  FqdnWithSubdomainWildcard(FQDN),
  Ip(IpAddr),
  Vsock(u32),
  IpSubnet(IpNet),
  UnixSocket(PathBuf),
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
#[class(uri)]
pub enum HostParseError {
  #[error("invalid IPv6 address: '{0}'")]
  InvalidIpv6(String),
  #[error("invalid host: '{0}'")]
  InvalidHost(String),
  #[error("invalid empty host: '{0}'")]
  InvalidEmptyHost(String),
  #[error("invalid host '{host}': {error}")]
  Fqdn {
    #[source]
    error: fqdn::Error,
    host: String,
  },
}

/// `--allow-net=unix:<path>` rules.
///
/// A leading `/` is an absolute POSIX path on every host, including
/// `ende compile --target=<unix>` from Windows (`Path::is_absolute()` on
/// Windows requires a drive letter, so `/var/run/docker.sock` would be
/// rejected). Otherwise fall back to host semantics so Windows named pipes
/// (`\\.\pipe\foo`) remain expressible as a scoped rule.
///
/// Host-side paths follow `PathQueryDescriptor`: `\\?\` verbatim prefixes
/// are stripped when lossless, and `\\.\` device paths are passed through
/// without `normalize_path` (that helper does not preserve the device
/// prefix). On Windows a leading `\` without a drive (`unix:\foo`) is not
/// absolute — use a drive letter, `\\.\pipe\name`, or a POSIX `/path`.
fn parse_unix_socket_allow_path(
  hostname: &str,
  rest: &str,
) -> Result<PathBuf, NetDescriptorParseError> {
  if rest.is_empty() {
    return Err(NetDescriptorParseError::InvalidUnixSocket(
      hostname.to_string(),
    ));
  }
  if rest.starts_with('/') {
    return Ok(normalize_posix_unix_socket_path(rest));
  }
  let path = strip_verbatim_prefix(Cow::Owned(PathBuf::from(rest)));
  let path_bytes = path.as_os_str().as_encoded_bytes();
  let is_windows_device_path = cfg!(windows)
    && path_bytes.starts_with(br"\\.\")
    && !path_bytes.contains(&b':');
  if is_windows_device_path {
    return Ok(path.into_owned());
  }
  if path.is_absolute() {
    return Ok(normalize_path(path).into_owned());
  }
  #[cfg(windows)]
  if rest.starts_with('\\') {
    return Err(NetDescriptorParseError::InvalidUnixSocketWindowsSlash(
      hostname.to_string(),
    ));
  }
  Err(NetDescriptorParseError::InvalidUnixSocket(
    hostname.to_string(),
  ))
}

fn normalize_posix_unix_socket_path(path: &str) -> PathBuf {
  debug_assert!(path.starts_with('/'));
  let mut out: Vec<&str> = Vec::new();
  for part in path.split('/') {
    match part {
      "" | "." => {}
      ".." => {
        let _ = out.pop();
      }
      p => out.push(p),
    }
  }
  if out.is_empty() {
    PathBuf::from("/")
  } else {
    PathBuf::from(format!("/{}", out.join("/")))
  }
}

/// Strip IPv6 zone index from an address string if present.
/// (e.g., fe80::1%eth0 or fe80::1%18)
fn strip_ipv6_zone_index(addr: &str) -> &str {
  if let Some(idx) = addr.find('%') {
    &addr[..idx]
  } else {
    addr
  }
}

impl Host {
  fn parse_for_query(s: &str) -> Result<Self, HostParseError> {
    Self::parse_inner(s, SubdomainWildcards::Disabled)
  }

  #[cfg(test)]
  fn parse_for_list(s: &str) -> Result<Self, HostParseError> {
    Self::parse_inner(s, SubdomainWildcards::Enabled)
  }

  fn parse_inner(
    s: &str,
    subdomain_wildcards: SubdomainWildcards,
  ) -> Result<Self, HostParseError> {
    if s.starts_with('[') && s.ends_with(']') {
      let ip_str = &s[1..s.len() - 1];
      let ip = strip_ipv6_zone_index(ip_str)
        .parse::<Ipv6Addr>()
        .map_err(|_| HostParseError::InvalidIpv6(s.to_string()))?;
      return Ok(Host::Ip(normalize_ip(IpAddr::V6(ip))));
    }
    let (without_trailing_dot, has_trailing_dot) =
      s.strip_suffix('.').map_or((s, false), |s| (s, true));

    let ip_result =
      strip_ipv6_zone_index(without_trailing_dot).parse::<IpAddr>();

    if let Ok(ip) = ip_result {
      if has_trailing_dot {
        return Err(HostParseError::InvalidHost(
          without_trailing_dot.to_string(),
        ));
      }
      Ok(Host::Ip(normalize_ip(ip)))
    } else if let Ok(ip_subnet) = s.parse::<IpNet>() {
      Ok(Host::IpSubnet(ip_subnet))
    } else {
      let lower = if s.chars().all(|c| c.is_ascii_lowercase()) {
        Cow::Borrowed(s)
      } else {
        Cow::Owned(s.to_ascii_lowercase())
      };
      let mut host_or_suffix = lower.as_ref();
      let mut has_subdomain_wildcard = false;
      if matches!(subdomain_wildcards, SubdomainWildcards::Enabled)
        && let Some(suffix) = lower.strip_prefix("*.")
      {
        host_or_suffix = suffix;
        has_subdomain_wildcard = true;
      }
      let fqdn = {
        use std::str::FromStr;
        FQDN::from_str(host_or_suffix).map_err(|e| HostParseError::Fqdn {
          error: e,
          host: s.to_string(),
        })?
      };
      if fqdn.is_root() {
        return Err(HostParseError::InvalidEmptyHost(s.to_string()));
      }
      if has_subdomain_wildcard {
        Ok(Host::FqdnWithSubdomainWildcard(fqdn))
      } else {
        Ok(Host::Fqdn(fqdn))
      }
    }
  }

  #[cfg(test)]
  #[track_caller]
  fn must_parse(s: &str) -> Self {
    Self::parse_for_list(s).unwrap()
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug, PartialOrd, Ord)]
pub struct NetDescriptor(pub Host, pub Option<u32>);

impl QueryDescriptor for NetDescriptor {
  type AllowDesc = NetDescriptor;
  type DenyDesc = NetDescriptor;

  fn flag_name() -> &'static str {
    "net"
  }

  fn display_name(&self) -> Cow<'_, str> {
    Cow::from(format!("{}", self))
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    allow.clone()
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    Some(self.clone())
  }

  fn as_deny(&self) -> Self::DenyDesc {
    self.clone()
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), false, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    if other.1.is_some() && self.1 != other.1 {
      return false;
    }
    match (&other.0, &self.0) {
      (Host::Fqdn(a), Host::Fqdn(b)) => a == b,
      (Host::FqdnWithSubdomainWildcard(a), Host::Fqdn(b)) => {
        b.is_subdomain_of(a)
      }
      (
        Host::FqdnWithSubdomainWildcard(a),
        Host::FqdnWithSubdomainWildcard(b),
      ) => a == b,
      (Host::Ip(a), Host::Ip(b)) => a == b,
      (Host::Vsock(a), Host::Vsock(b)) => a == b,
      // Allow rules must use the exact spelling. macOS volumes may be either
      // case-sensitive or case-insensitive, and folding here would broaden an
      // allow rule on a case-sensitive volume.
      (Host::UnixSocket(a), Host::UnixSocket(b)) => a == b,
      (Host::IpSubnet(a), Host::Ip(b)) => a.contains(b),
      _ => false,
    }
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    if other.1.is_some() && self.1 != other.1 {
      return false;
    }
    match (&other.0, &self.0) {
      // Deny rules conservatively fold socket paths on platforms whose usual
      // filesystems are case-insensitive, preventing a case-variant spelling
      // from bypassing the rule.
      (Host::UnixSocket(a), Host::UnixSocket(b)) => {
        comparison_path(a) == comparison_path(b)
      }
      _ => self.matches_allow(other),
    }
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    self.matches_allow(other)
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self.matches_deny(other)
  }

  fn overlaps_deny(&self, _other: &Self::DenyDesc) -> bool {
    false
  }
}

impl AllowDescriptor for NetDescriptor {
  type QueryDesc<'a> = NetDescriptor;
  type DenyDesc = NetDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    match (self.1.is_some(), other.1.is_some()) {
      (true, false) => Ordering::Less,
      (false, true) => Ordering::Greater,
      (true, true) | (false, false) => match self.0.cmp(&other.0) {
        Ordering::Equal => self.1.cmp(&other.1),
        ordering => ordering,
      },
    }
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    match self.cmp_allow(other) {
      Ordering::Equal => Ordering::Greater,
      ordering => ordering,
    }
  }
}

impl DenyDescriptor for NetDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    self.cmp_allow(other)
  }
}

impl NetDescriptor {
  pub fn into_import(self) -> ImportDescriptor {
    ImportDescriptor(self)
  }
}

#[derive(Debug, thiserror::Error)]
pub enum NetDescriptorParseError {
  #[error("invalid value '{0}': URLs are not supported, only domains and IPs")]
  Url(String),
  #[error("invalid IPv6 address in '{hostname}': '{ip}'")]
  InvalidIpv6 { hostname: String, ip: String },
  #[error("invalid port in '{hostname}': '{port}'")]
  InvalidPort { hostname: String, port: String },
  #[error("invalid host: '{0}'")]
  InvalidHost(String),
  #[error("invalid empty port in '{0}'")]
  EmptyPort(String),
  #[error("ipv6 addresses must be enclosed in square brackets: '{0}'")]
  Ipv6MissingSquareBrackets(String),
  #[error("{0}")]
  Host(#[from] HostParseError),
  #[error("invalid vsock: '{0}'")]
  InvalidVsock(String),
  #[error("invalid unix socket: '{0}' (path must be absolute and non-empty)")]
  InvalidUnixSocket(String),
  #[error(
    "invalid unix socket: '{0}' (on Windows a leading '\\' is not an absolute path; use a drive letter, \\\\.\\pipe\\name, or a POSIX /path)"
  )]
  InvalidUnixSocketWindowsSlash(String),
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum NetDescriptorFromUrlParseError {
  #[class(type)]
  #[error("Missing host in url: '{0}'")]
  MissingHost(Url),
  #[class(inherit)]
  #[error("{0}")]
  Host(#[from] HostParseError),
}

impl NetDescriptor {
  pub fn parse_for_query(
    hostname: &str,
  ) -> Result<Self, NetDescriptorParseError> {
    Self::parse_inner(hostname, SubdomainWildcards::Disabled)
  }

  pub fn parse_for_list(
    hostname: &str,
  ) -> Result<Self, NetDescriptorParseError> {
    Self::parse_inner(hostname, SubdomainWildcards::Enabled)
  }

  fn parse_inner(
    hostname: &str,
    subdomain_wildcards: SubdomainWildcards,
  ) -> Result<Self, NetDescriptorParseError> {
    #[cfg(unix)]
    if let Some(vsock) = hostname.strip_prefix("vsock:") {
      let mut split = vsock.split(':');
      let Some(cid) = split.next().and_then(|c| {
        if c == "-1" {
          Some(u32::MAX)
        } else {
          c.parse().ok()
        }
      }) else {
        return Err(NetDescriptorParseError::InvalidVsock(hostname.into()));
      };
      let Some(port) = split.next().and_then(|p| p.parse().ok()) else {
        return Err(NetDescriptorParseError::InvalidVsock(hostname.into()));
      };
      return Ok(NetDescriptor(Host::Vsock(cid), Some(port)));
    }

    if let Some(rest) = hostname.strip_prefix("unix:") {
      let path = parse_unix_socket_allow_path(hostname, rest)?;
      return Ok(NetDescriptor(Host::UnixSocket(path), None));
    }

    if hostname.starts_with("http://") || hostname.starts_with("https://") {
      return Err(NetDescriptorParseError::Url(hostname.to_string()));
    }

    if let Ok(socket) = hostname.parse::<SocketAddr>() {
      return Ok(NetDescriptor(
        Host::Ip(normalize_ip(socket.ip())),
        Some(socket.port().into()),
      ));
    }

    // If this is a IPv6 address enclosed in square brackets, parse it as such.
    if hostname.starts_with('[') {
      if let Some((ip, after)) = hostname.split_once(']') {
        let ip_str = &ip[1..];
        let ip =
          strip_ipv6_zone_index(ip_str)
            .parse::<Ipv6Addr>()
            .map_err(|_| NetDescriptorParseError::InvalidIpv6 {
              hostname: hostname.to_string(),
              ip: ip_str.to_string(),
            })?;
        let port = if let Some(port) = after.strip_prefix(':') {
          let port = port.parse::<u16>().map_err(|_| {
            NetDescriptorParseError::InvalidPort {
              hostname: hostname.to_string(),
              port: port.to_string(),
            }
          })?;
          Some(port)
        } else if after.is_empty() {
          None
        } else {
          return Err(NetDescriptorParseError::InvalidHost(
            hostname.to_string(),
          ));
        };
        return Ok(NetDescriptor(
          Host::Ip(normalize_ip(IpAddr::V6(ip))),
          port.map(Into::into),
        ));
      } else {
        return Err(NetDescriptorParseError::InvalidHost(hostname.to_string()));
      }
    }

    // Otherwise it is an IPv4 address or a FQDN with an optional port.
    let (host, port) = match hostname.split_once(':') {
      Some((_, "")) => {
        return Err(NetDescriptorParseError::EmptyPort(hostname.to_string()));
      }
      Some((host, port)) => (host, port),
      None => (hostname, ""),
    };
    let host = Host::parse_inner(host, subdomain_wildcards)?;

    let port = if port.is_empty() {
      None
    } else {
      let port = port.parse::<u16>().map_err(|_| {
        // If the user forgot to enclose an IPv6 address in square brackets, we
        // should give them a hint. There are always at least two colons in an
        // IPv6 address, so this heuristic finds likely a bare IPv6 address.
        if port.contains(':') {
          NetDescriptorParseError::Ipv6MissingSquareBrackets(
            hostname.to_string(),
          )
        } else {
          NetDescriptorParseError::InvalidPort {
            hostname: hostname.to_string(),
            port: port.to_string(),
          }
        }
      })?;
      Some(port)
    };

    Ok(NetDescriptor(host, port.map(Into::into)))
  }

  pub fn from_url(url: &Url) -> Result<Self, NetDescriptorFromUrlParseError> {
    let host = url.host_str().ok_or_else(|| {
      NetDescriptorFromUrlParseError::MissingHost(url.clone())
    })?;
    let host = Host::parse_for_query(host)?;
    let port = url.port_or_known_default();
    Ok(NetDescriptor(host, port.map(Into::into)))
  }

  pub fn from_vsock(
    cid: u32,
    port: u32,
  ) -> Result<Self, NetDescriptorParseError> {
    Ok(NetDescriptor(Host::Vsock(cid), Some(port)))
  }
}

impl fmt::Display for NetDescriptor {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match &self.0 {
      Host::Fqdn(fqdn) => write!(f, "{fqdn}"),
      Host::FqdnWithSubdomainWildcard(fqdn) => write!(f, "*.{fqdn}"),
      Host::IpSubnet(ip_subnet) => write!(f, "{ip_subnet}"),
      Host::Ip(IpAddr::V4(ip)) => write!(f, "{ip}"),
      Host::Ip(IpAddr::V6(ip)) => write!(f, "[{ip}]"),
      Host::Vsock(cid) => write!(f, "vsock:{cid}"),
      Host::UnixSocket(path) => write!(f, "unix:{}", path.display()),
    }?;
    if let Some(port) = self.1 {
      write!(f, ":{}", port)?;
    }
    Ok(())
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct ImportDescriptor(NetDescriptor);

impl QueryDescriptor for ImportDescriptor {
  type AllowDesc = ImportDescriptor;
  type DenyDesc = ImportDescriptor;

  fn flag_name() -> &'static str {
    "import"
  }

  fn display_name(&self) -> Cow<'_, str> {
    self.0.display_name()
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    Self(NetDescriptor::from_allow(&allow.0))
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    self.0.as_allow().map(ImportDescriptor)
  }

  fn as_deny(&self) -> Self::DenyDesc {
    Self(self.0.as_deny())
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), false, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    self.0.matches_allow(&other.0)
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.matches_deny(&other.0)
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    self.0.revokes(&other.0)
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.stronger_than_deny(&other.0)
  }

  fn overlaps_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.overlaps_deny(&other.0)
  }
}

impl ImportDescriptor {
  pub fn parse_for_list(
    specifier: &str,
  ) -> Result<Self, NetDescriptorParseError> {
    Ok(ImportDescriptor(NetDescriptor::parse_for_list(specifier)?))
  }

  pub fn from_url(url: &Url) -> Result<Self, NetDescriptorFromUrlParseError> {
    Ok(ImportDescriptor(NetDescriptor::from_url(url)?))
  }
}

impl AllowDescriptor for ImportDescriptor {
  type QueryDesc<'a> = ImportDescriptor;
  type DenyDesc = ImportDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    self.0.cmp_allow(&other.0)
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    AllowDescriptor::cmp_deny(&self.0, &other.0)
  }
}

impl DenyDescriptor for ImportDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    DenyDescriptor::cmp_deny(&self.0, &other.0)
  }
}

#[derive(Debug, thiserror::Error)]
#[error("Empty env not allowed")]
pub struct EnvDescriptorParseError;

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum EnvDescriptor {
  Name(EnvVarName),
  PrefixPattern(EnvVarName),
}

fn cmp_env_descriptor(a: &EnvDescriptor, b: &EnvDescriptor) -> Ordering {
  match a {
    EnvDescriptor::Name(self_name) => match b {
      EnvDescriptor::Name(other_name) => self_name.cmp(other_name),
      EnvDescriptor::PrefixPattern(_) => Ordering::Less,
    },
    EnvDescriptor::PrefixPattern(self_pattern) => match b {
      EnvDescriptor::Name(_) => Ordering::Greater,
      // for patterns, prefer more specific items first
      EnvDescriptor::PrefixPattern(other_pattern) => {
        other_pattern.cmp(self_pattern)
      }
    },
  }
}

impl EnvDescriptor {
  pub fn new(env: Cow<'_, str>) -> Self {
    if let Some(prefix_pattern) = env.as_ref().strip_suffix('*') {
      Self::PrefixPattern(EnvVarName::new(Cow::Borrowed(prefix_pattern)))
    } else {
      Self::Name(EnvVarName::new(env))
    }
  }
}

impl AllowDescriptor for EnvDescriptor {
  type QueryDesc<'a> = EnvQueryDescriptor<'a>;
  type DenyDesc = EnvDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    cmp_env_descriptor(self, other)
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    match cmp_env_descriptor(self, other) {
      Ordering::Equal => Ordering::Greater,
      ordering => ordering,
    }
  }
}

impl DenyDescriptor for EnvDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    cmp_env_descriptor(self, other)
  }
}

#[derive(Clone, Debug)]
enum EnvQueryDescriptorInner<'a> {
  Name(EnvVarNameRef<'a>),
  PrefixPattern(EnvVarNameRef<'a>),
}

#[derive(Clone, Debug)]
pub struct EnvQueryDescriptor<'a>(EnvQueryDescriptorInner<'a>);

impl<'a> EnvQueryDescriptor<'a> {
  pub fn new(env: Cow<'a, str>) -> Self {
    Self(EnvQueryDescriptorInner::Name(EnvVarNameRef::new(env)))
  }
}

impl QueryDescriptor for EnvQueryDescriptor<'_> {
  type AllowDesc = EnvDescriptor;
  type DenyDesc = EnvDescriptor;

  fn flag_name() -> &'static str {
    "env"
  }

  fn display_name(&self) -> Cow<'_, str> {
    Cow::from(match &self.0 {
      EnvQueryDescriptorInner::Name(env_var_name) => env_var_name.as_ref(),
      EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
        env_var_name.as_ref()
      }
    })
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    match allow {
      Self::AllowDesc::Name(s) => {
        Self(EnvQueryDescriptorInner::Name(s.as_env_var_name_ref()))
      }
      Self::AllowDesc::PrefixPattern(s) => Self(
        EnvQueryDescriptorInner::PrefixPattern(s.as_env_var_name_ref()),
      ),
    }
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    Some(match &self.0 {
      EnvQueryDescriptorInner::Name(env_var_name) => {
        Self::AllowDesc::Name(env_var_name.clone().into_owned())
      }
      EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
        Self::AllowDesc::PrefixPattern(env_var_name.clone().into_owned())
      }
    })
  }

  fn as_deny(&self) -> Self::DenyDesc {
    match &self.0 {
      EnvQueryDescriptorInner::Name(env_var_name) => {
        Self::DenyDesc::Name(env_var_name.clone().into_owned())
      }
      EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
        Self::DenyDesc::PrefixPattern(env_var_name.clone().into_owned())
      }
    }
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), false, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    match other {
      Self::AllowDesc::Name(n) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => n == env_var_name,
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          env_var_name.as_ref().starts_with(n.as_ref())
        }
      },
      Self::AllowDesc::PrefixPattern(p) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => {
          env_var_name.as_ref().starts_with(p.as_ref())
        }
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          env_var_name.as_ref().starts_with(p.as_ref())
        }
      },
    }
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    match other {
      Self::AllowDesc::Name(n) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => n == env_var_name,
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          env_var_name.as_ref().starts_with(n.as_ref())
        }
      },
      Self::AllowDesc::PrefixPattern(p) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => {
          env_var_name.as_ref().starts_with(p.as_ref())
        }
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          p == env_var_name
        }
      },
    }
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    match other {
      Self::AllowDesc::Name(n) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => n == env_var_name,
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          env_var_name.as_ref().starts_with(n.as_ref())
        }
      },
      Self::AllowDesc::PrefixPattern(p) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => {
          env_var_name.as_ref().starts_with(p.as_ref())
        }
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          p == env_var_name
        }
      },
    }
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    match other {
      Self::AllowDesc::Name(n) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => n == env_var_name,
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          env_var_name.as_ref().starts_with(n.as_ref())
        }
      },
      Self::AllowDesc::PrefixPattern(p) => match &self.0 {
        EnvQueryDescriptorInner::Name(env_var_name) => {
          env_var_name.as_ref().starts_with(p.as_ref())
        }
        EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
          p == env_var_name
        }
      },
    }
  }

  fn overlaps_deny(&self, _other: &Self::DenyDesc) -> bool {
    false
  }
}

impl AsRef<str> for EnvQueryDescriptor<'_> {
  fn as_ref(&self) -> &str {
    match &self.0 {
      EnvQueryDescriptorInner::Name(env_var_name) => env_var_name.as_ref(),
      EnvQueryDescriptorInner::PrefixPattern(env_var_name) => {
        env_var_name.as_ref()
      }
    }
  }
}

#[derive(Clone, Debug)]
pub enum RunQueryDescriptor<'a> {
  Path(PathQueryDescriptor<'a>),
  /// This variant won't actually grant permissions because the path of
  /// the executable is unresolved. It's mostly used so that prompts and
  /// everything works the same way as when the command is resolved,
  /// meaning that a script can't tell
  /// if a command is resolved or not based on how long something
  /// takes to ask for permissions.
  Name(String),
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum PathResolveError {
  #[class(inherit)]
  #[error("failed resolving cwd: {0}")]
  CwdResolve(#[source] std::io::Error),
  #[class(inherit)]
  #[error(transparent)]
  Canonicalize(std::io::Error),
  #[class(inherit)]
  #[error(transparent)]
  NotFound(std::io::Error),
  #[class(generic)]
  #[error("Empty path is not allowed")]
  EmptyPath,
}

impl PathResolveError {
  pub fn kind(&self) -> std::io::ErrorKind {
    match self {
      Self::CwdResolve(e) | Self::Canonicalize(e) | Self::NotFound(e) => {
        e.kind()
      }
      Self::EmptyPath => std::io::ErrorKind::InvalidData,
    }
  }

  pub fn into_io_error(self) -> std::io::Error {
    match self {
      Self::CwdResolve(e) | Self::Canonicalize(e) | Self::NotFound(e) => e,
      PathResolveError::EmptyPath => {
        std::io::Error::new(self.kind(), format!("{}", self))
      }
    }
  }
}

impl<'a> RunQueryDescriptor<'a> {
  pub fn parse(
    requested: &'a str,
    sys: &impl which::WhichSys,
  ) -> Result<Self, PathResolveError> {
    if AllowRunDescriptor::is_path(requested) {
      let path = Path::new(requested);
      let resolved = PathQueryDescriptor::new(sys, Cow::Borrowed(path))?;
      Ok(RunQueryDescriptor::Path(resolved))
    } else {
      let cwd = sys
        .env_current_dir()
        .map_err(PathResolveError::CwdResolve)?;
      match which::which_in(sys.clone(), requested, sys.env_var_os("PATH"), cwd)
      {
        Ok(resolved) => {
          let cmp_path = comparison_path(&resolved);
          Ok(RunQueryDescriptor::Path(PathQueryDescriptor {
            path: Cow::Owned(resolved),
            cmp_path,
            requested: Some(requested.to_string()),
            is_windows_device_path: false,
            real: None,
            real_keeps_leaf: false,
          }))
        }
        Err(_) => Ok(RunQueryDescriptor::Name(requested.to_string())),
      }
    }
  }
}

impl QueryDescriptor for RunQueryDescriptor<'_> {
  type AllowDesc = AllowRunDescriptor;
  type DenyDesc = DenyRunDescriptor;

  fn flag_name() -> &'static str {
    "run"
  }

  fn display_name(&self) -> Cow<'_, str> {
    match self {
      RunQueryDescriptor::Path(path) => path.display_name(),
      RunQueryDescriptor::Name(name) => Cow::Borrowed(name),
    }
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    RunQueryDescriptor::Path(allow.0.as_query_descriptor())
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    match self {
      RunQueryDescriptor::Path(path) => {
        Some(AllowRunDescriptor(path.as_descriptor()))
      }
      RunQueryDescriptor::Name(_) => None,
    }
  }

  fn as_deny(&self) -> Self::DenyDesc {
    match self {
      RunQueryDescriptor::Path(path) => match &path.requested {
        Some(requested) => {
          if requested.contains('/')
            || (cfg!(windows) && requested.contains("\\"))
          {
            DenyRunDescriptor::Path(path.as_descriptor())
          } else {
            DenyRunDescriptor::Name(requested.clone())
          }
        }
        None => DenyRunDescriptor::Path(path.as_descriptor()),
      },
      RunQueryDescriptor::Name(name) => DenyRunDescriptor::Name(name.clone()),
    }
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), false, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    match self {
      RunQueryDescriptor::Path(path) => path.is_allowed_exactly(&other.0),
      RunQueryDescriptor::Name(_) => false,
    }
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    match other {
      DenyRunDescriptor::Name(deny_desc) => match self {
        RunQueryDescriptor::Path(path) => {
          denies_run_name(deny_desc, &path.path)
        }
        RunQueryDescriptor::Name(query) => query == deny_desc,
      },
      DenyRunDescriptor::Path(deny_desc) => match self {
        RunQueryDescriptor::Path(path) => path.starts_with(deny_desc),
        RunQueryDescriptor::Name(query) => {
          denies_run_name(query, &deny_desc.path)
        }
      },
    }
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    match self {
      RunQueryDescriptor::Path(path) => {
        if *path == other.0 {
          return true;
        }
        match &path.requested {
          Some(requested) if AllowRunDescriptor::is_path(requested) => false,
          None => false, // is path
          Some(requested) => denies_run_name(requested, &other.0.path),
        }
      }
      RunQueryDescriptor::Name(query) => denies_run_name(query, &other.0.path),
    }
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self.matches_deny(other)
  }

  fn overlaps_deny(&self, _other: &Self::DenyDesc) -> bool {
    false
  }
}

pub enum RunDescriptorArg {
  Name(String),
  Path(PathBuf),
}

pub enum AllowRunDescriptorParseResult {
  /// An error occurred getting the descriptor that should
  /// be surfaced as a warning when launching ende, but should
  /// be ignored when creating a worker.
  Unresolved(Box<which::Error>),
  Descriptor(AllowRunDescriptor),
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum RunDescriptorParseError {
  #[class(generic)]
  #[error("{0}")]
  Which(#[from] which::Error),
  #[class(inherit)]
  #[error("{0}")]
  PathResolve(#[from] PathResolveError),
  #[class(generic)]
  #[error("Empty run query is not allowed")]
  EmptyRunQuery,
}

#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct AllowRunDescriptor(pub PathDescriptor);

impl AllowRunDescriptor {
  pub fn parse(
    text: &str,
    cwd: &Path,
    sys: &impl WhichSys,
  ) -> Result<AllowRunDescriptorParseResult, which::Error> {
    let is_path = Self::is_path(text);
    let path = if is_path {
      Cow::Borrowed(Path::new(text))
    } else {
      match which::which_in(
        sys.clone(),
        text,
        sys.env_var_os("PATH"),
        cwd.to_path_buf(),
      ) {
        Ok(path) => Cow::Owned(path),
        Err(err) => match err {
          which::Error::CannotGetCurrentDirAndPathListEmpty => {
            return Err(err);
          }
          which::Error::CannotFindBinaryPath
          | which::Error::CannotCanonicalize => {
            return Ok(AllowRunDescriptorParseResult::Unresolved(Box::new(
              err,
            )));
          }
        },
      }
    };
    let path = PathDescriptor::new_known_cwd(path, cwd);
    Ok(AllowRunDescriptorParseResult::Descriptor(
      AllowRunDescriptor(path),
    ))
  }

  pub fn is_path(text: &str) -> bool {
    if cfg!(windows) {
      text.contains('/') || text.contains('\\') || Path::new(text).is_absolute()
    } else {
      text.contains('/')
    }
  }
}

impl AllowDescriptor for AllowRunDescriptor {
  type QueryDesc<'a> = RunQueryDescriptor<'a>;
  type DenyDesc = DenyRunDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    self.0.cmp_allow_allow(&other.0)
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    match other {
      DenyRunDescriptor::Name(_) => Ordering::Less,
      DenyRunDescriptor::Path(_) => Ordering::Greater,
    }
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum DenyRunDescriptor {
  /// Warning: You may want to construct with `RunDescriptor::from()` for case
  /// handling.
  Name(String),
  /// Warning: You may want to construct with `RunDescriptor::from()` for case
  /// handling.
  Path(PathDescriptor),
}

impl DenyDescriptor for DenyRunDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    match self {
      DenyRunDescriptor::Name(self_name) => match other {
        DenyRunDescriptor::Name(other_name) => self_name.cmp(other_name),
        DenyRunDescriptor::Path(_) => Ordering::Greater,
      },
      DenyRunDescriptor::Path(self_path) => match other {
        DenyRunDescriptor::Name(_) => Ordering::Less,
        DenyRunDescriptor::Path(other_path) => {
          self_path.cmp_deny_deny(other_path)
        }
      },
    }
  }
}

impl DenyRunDescriptor {
  pub fn parse(text: &str, cwd: &Path) -> Self {
    if text.contains('/') || cfg!(windows) && text.contains('\\') {
      let path =
        PathDescriptor::new_known_cwd(Cow::Borrowed(Path::new(&text)), cwd);
      DenyRunDescriptor::Path(path)
    } else {
      DenyRunDescriptor::Name(text.to_string())
    }
  }
}

fn denies_run_name(name: &str, cmd_path: &Path) -> bool {
  let Some(file_stem) = cmd_path.file_stem() else {
    return false;
  };
  let Some(file_stem) = file_stem.to_str() else {
    return false;
  };
  if file_stem.len() < name.len() {
    return false;
  }
  let (prefix, suffix) = file_stem.split_at(name.len());
  if !prefix.eq_ignore_ascii_case(name) {
    return false;
  }
  // be broad and consider anything like `deno.something` as matching deny perms
  suffix.is_empty() || suffix.starts_with('.')
}

pub struct SpecialFilePathQueryDescriptor<'a> {
  path: Cow<'a, Path>,
  requested: Option<String>,
  canonicalized: bool,
  /// (Ende only.) Whether the whole path resolved (the file was there),
  /// not only the folders on it that exist.
  fully_resolved: bool,
}

impl<'a> SpecialFilePathQueryDescriptor<'a> {
  /// Construct from a `PathQueryDescriptor` without resolving symlinks.
  ///
  /// Used by no-follow access modes (lstat, readlink, readdir, etc.) where
  /// canonicalizing would change semantics by resolving the final path
  /// component. The /proc, /dev, /sys prefix guard in `check_special_file`
  /// still applies — it just uses the un-resolved path.
  pub fn from_path_query_no_canonicalize(
    path: PathQueryDescriptor<'a>,
  ) -> Self {
    let PathQueryDescriptor {
      path, requested, ..
    } = path;
    Self {
      path,
      requested,
      canonicalized: false,
      fully_resolved: false,
    }
  }

  pub fn parse(
    sys: &impl sys_traits::FsCanonicalize,
    path: PathQueryDescriptor<'a>,
  ) -> Result<Self, PathResolveError> {
    let PathQueryDescriptor {
      is_windows_device_path,
      path,
      cmp_path: _,
      requested,
      real: _,
      real_keeps_leaf: _,
    } = path;
    // On Linux, /proc may contain magic links that we don't want to resolve
    let is_linux_special_path = cfg!(target_os = "linux")
      && (path.starts_with("/proc") || path.starts_with("/dev"));
    let needs_canonicalization =
      !is_windows_device_path && !is_linux_special_path;
    if needs_canonicalization {
      let original_path = path;
      // (Ende only.) The whole path first, to tell whether the file is there.
      let (new_path, fully_resolved) = match sys.fs_canonicalize(&original_path)
      {
        Ok(new_path) => (new_path, true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (
          deno_path_util::fs::canonicalize_path_maybe_not_exists(
            sys,
            &original_path,
          )
          .map_err(PathResolveError::Canonicalize)?,
          false,
        ),
        Err(err) => return Err(PathResolveError::Canonicalize(err)),
      };
      Ok(Self {
        requested: requested
          .or_else(|| Some(original_path.to_string_lossy().into_owned())),
        path: Cow::Owned(new_path),
        canonicalized: true,
        fully_resolved,
      })
    } else {
      Ok(Self {
        path,
        requested,
        canonicalized: false,
        fully_resolved: false,
      })
    }
  }

  /// As [`Self::parse`] for a path already resolved to `real` (by the
  /// sandbox's own check, for the app's check of the same operation).
  fn resolved_as(path: PathQueryDescriptor<'a>, real: &Path) -> Self {
    Self {
      requested: path
        .requested
        .or_else(|| Some(path.path.to_string_lossy().into_owned())),
      path: Cow::Owned(real.to_path_buf()),
      canonicalized: true,
      fully_resolved: true,
    }
  }

  /// Where the path really is, in comparison form, when it was resolved.
  fn real_for_match(&self) -> Option<PathBuf> {
    self.canonicalized.then(|| {
      comparison_path(&strip_verbatim_prefix(Cow::Borrowed(&self.path)))
    })
  }
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum SysDescriptorParseError {
  #[class(type)]
  #[error("unknown system info kind \"{0}\"")]
  InvalidKind(String),
  #[class(generic)]
  #[error("Empty sys not allowed")]
  Empty, // Error
}

#[derive(Clone, Eq, PartialEq, Hash, Debug, PartialOrd, Ord)]
pub struct SysDescriptor(String);

impl SysDescriptor {
  pub fn parse(kind: String) -> Result<Self, SysDescriptorParseError> {
    match kind.as_str() {
      "hostname" | "inspector" | "osRelease" | "osUptime" | "loadavg"
      | "networkInterfaces" | "systemMemoryInfo" | "uid" | "gid" | "cpus"
      | "homedir" | "getegid" | "statfs" | "getPriority" | "setPriority"
      | "userInfo" | "setegid" | "seteuid" | "setgid" | "setuid" | "ca"
      | "umask" => Ok(Self(kind)),

      // the underlying permission check changed to `userInfo` to better match the API,
      // alias this to avoid breaking existing projects with `--allow-sys=username`
      "username" => Ok(Self("userInfo".into())),
      _ => Err(SysDescriptorParseError::InvalidKind(kind)),
    }
  }

  pub fn into_string(self) -> String {
    self.0
  }
}

impl QueryDescriptor for SysDescriptor {
  type AllowDesc = SysDescriptor;
  type DenyDesc = SysDescriptor;

  fn flag_name() -> &'static str {
    "sys"
  }

  fn display_name(&self) -> Cow<'_, str> {
    Cow::from(self.0.to_string())
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    allow.clone()
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    Some(self.clone())
  }

  fn as_deny(&self) -> Self::DenyDesc {
    self.clone()
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), false, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    self == other
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    self == other
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    self == other
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self == other
  }

  fn overlaps_deny(&self, _other: &Self::DenyDesc) -> bool {
    false
  }
}

impl AllowDescriptor for SysDescriptor {
  type QueryDesc<'a> = SysDescriptor;
  type DenyDesc = SysDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    self.cmp(other)
  }

  fn cmp_deny(&self, _other: &Self::DenyDesc) -> Ordering {
    Ordering::Greater
  }
}

impl DenyDescriptor for SysDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    self.cmp(other)
  }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct FfiQueryDescriptor<'a>(pub PathQueryDescriptor<'a>);

impl QueryDescriptor for FfiQueryDescriptor<'_> {
  type AllowDesc = FfiDescriptor;
  type DenyDesc = FfiDescriptor;

  fn flag_name() -> &'static str {
    "ffi"
  }

  fn display_name(&self) -> Cow<'_, str> {
    self.0.display_name()
  }

  fn from_allow(allow: &Self::AllowDesc) -> Self {
    allow.0.as_query_descriptor().into_ffi()
  }

  fn as_allow(&self) -> Option<Self::AllowDesc> {
    Some(FfiDescriptor(self.0.as_descriptor()))
  }

  fn as_deny(&self) -> Self::DenyDesc {
    FfiDescriptor(self.0.as_descriptor())
  }

  fn check_in_permission(
    &self,
    perm: &mut UnaryPermission<Self::AllowDesc>,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      perm,
      Self::flag_name(),
      ()
    );
    perm.check_desc(Some(self), true, api_name)
  }

  fn matches_allow(&self, other: &Self::AllowDesc) -> bool {
    self.0.is_within_allow(&other.0)
  }

  fn matches_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.is_within_deny(&other.0)
  }

  fn revokes(&self, other: &Self::AllowDesc) -> bool {
    self.matches_allow(other)
  }

  fn stronger_than_deny(&self, other: &Self::DenyDesc) -> bool {
    self.0.holds_deny(&other.0)
  }

  fn overlaps_deny(&self, other: &Self::DenyDesc) -> bool {
    self.stronger_than_deny(other)
  }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct FfiDescriptor(pub PathDescriptor);

impl AllowDescriptor for FfiDescriptor {
  type QueryDesc<'a> = FfiQueryDescriptor<'a>;
  type DenyDesc = FfiDescriptor;

  fn cmp_allow(&self, other: &Self) -> Ordering {
    self.0.cmp_allow_allow(&other.0)
  }

  fn cmp_deny(&self, other: &Self::DenyDesc) -> Ordering {
    self.0.cmp_allow_deny(&other.0)
  }
}

impl DenyDescriptor for FfiDescriptor {
  fn cmp_deny(&self, other: &Self) -> Ordering {
    self.0.cmp_deny_deny(&other.0)
  }
}

impl UnaryPermission<ReadDescriptor> {
  pub fn query(&self, desc: Option<&ReadQueryDescriptor>) -> PermissionState {
    self.query_desc(desc, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(
    &mut self,
    path: Option<&ReadQueryDescriptor>,
  ) -> PermissionState {
    self.request_desc(path)
  }

  pub fn revoke(
    &mut self,
    desc: Option<&ReadQueryDescriptor>,
  ) -> PermissionState {
    self.revoke_desc(desc)
  }

  pub fn check(
    &mut self,
    desc: &ReadQueryDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      ReadQueryDescriptor::flag_name(),
      desc.display_name()
    );
    self.check_desc(Some(desc), true, api_name)
  }

  #[inline]
  pub fn check_partial(
    &mut self,
    desc: &ReadQueryDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      ReadQueryDescriptor::flag_name(),
      desc.display_name()
    );
    self.check_desc(Some(desc), false, api_name)
  }

  pub fn check_all(
    &mut self,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      ReadQueryDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, false, api_name)
  }
}

impl UnaryPermission<WriteDescriptor> {
  pub fn query(&self, path: Option<&WriteQueryDescriptor>) -> PermissionState {
    self.query_desc(path, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(
    &mut self,
    path: Option<&WriteQueryDescriptor>,
  ) -> PermissionState {
    self.request_desc(path)
  }

  pub fn revoke(
    &mut self,
    path: Option<&WriteQueryDescriptor>,
  ) -> PermissionState {
    self.revoke_desc(path)
  }

  pub fn check(
    &mut self,
    path: &WriteQueryDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      WriteQueryDescriptor::flag_name(),
      path.display_name()
    );
    self.check_desc(Some(path), true, api_name)
  }

  #[inline]
  pub fn check_partial(
    &mut self,
    path: &WriteQueryDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      WriteQueryDescriptor::flag_name(),
      path.display_name()
    );
    self.check_desc(Some(path), false, api_name)
  }

  pub fn check_all(
    &mut self,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      WriteQueryDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, false, api_name)
  }
}

impl UnaryPermission<NetDescriptor> {
  pub fn query(&self, host: Option<&NetDescriptor>) -> PermissionState {
    self.query_desc(host, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(&mut self, host: Option<&NetDescriptor>) -> PermissionState {
    self.request_desc(host)
  }

  pub fn revoke(&mut self, host: Option<&NetDescriptor>) -> PermissionState {
    self.revoke_desc(host)
  }

  pub fn check(
    &mut self,
    host: &NetDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      NetDescriptor::flag_name(),
      host.display_name()
    );
    self.check_desc(Some(host), false, api_name)
  }

  pub fn check_all(&mut self) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      NetDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, false, None)
  }

  /// Check if a resolved IP address is explicitly denied.
  ///
  /// This is used after DNS resolution to ensure that deny rules written as
  /// IP literals (e.g. `--deny-net=127.0.0.1`) also block connections made
  /// via hostname aliases that resolve to the denied IP (e.g. numeric forms
  /// like `2130706433` which the OS resolver maps to `127.0.0.1`).
  ///
  /// Only checks deny rules — the allow check has already been performed
  /// against the original hostname.
  pub fn check_resolved_ip_deny(
    &mut self,
    desc: &NetDescriptor,
  ) -> Result<(), PermissionDeniedError> {
    check_deny_only(self, desc)
  }
}

/// Checks a descriptor against the deny rules of a permission, ignoring
/// everything that would grant it.
///
/// Used by the post-DNS-resolution checks, where the allow side has already
/// been decided by an earlier check against the hostname the user wrote and
/// only the deny rules still have something to say about the address that
/// hostname turned out to point at.
fn check_deny_only<TAllow, TQuery>(
  perm: &UnaryPermission<TAllow>,
  desc: &TQuery,
) -> Result<(), PermissionDeniedError>
where
  TAllow: AllowDescriptor,
  TQuery: QueryDescriptor<AllowDesc = TAllow, DenyDesc = TAllow::DenyDesc>,
{
  let info = format_display_name(desc.display_name()).into_owned();
  let denied = || {
    PermissionState::permission_denied_error(
      TQuery::flag_name(),
      Some(info.as_str()),
      PermissionState::Denied,
    )
  };
  if perm.flag_denied_global {
    return Err(denied());
  }
  for item in perm.descriptors.iter() {
    match item {
      UnaryPermissionDesc::FlagDenied(v)
      | UnaryPermissionDesc::FlagIgnored(v)
        if desc.matches_deny(v) =>
      {
        return Err(denied());
      }
      _ => {}
    }
  }
  Ok(())
}

impl UnaryPermission<ImportDescriptor> {
  pub fn query(&self, host: Option<&ImportDescriptor>) -> PermissionState {
    self.query_desc(host, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(
    &mut self,
    host: Option<&ImportDescriptor>,
  ) -> PermissionState {
    self.request_desc(host)
  }

  pub fn revoke(&mut self, host: Option<&ImportDescriptor>) -> PermissionState {
    self.revoke_desc(host)
  }

  pub fn check(
    &mut self,
    host: &ImportDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      ImportDescriptor::flag_name(),
      host.display_name()
    );
    self.check_desc(Some(host), false, api_name)
  }

  pub fn check_all(&mut self) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      ImportDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, false, None)
  }

  /// Check if a resolved IP address is explicitly denied.
  ///
  /// The `--deny-import` check runs against the specifier's hostname before
  /// any DNS lookup, so a name that resolves to a denied IP (a wildcard DNS
  /// alias like `127.0.0.1.nip.io`, or simply an attacker-controlled record
  /// pointing at loopback) passes it. Re-checking the address the connection
  /// actually goes to closes that gap, mirroring
  /// `UnaryPermission<NetDescriptor>::check_resolved_ip_deny`.
  ///
  /// Only checks deny rules — the allow check has already been performed
  /// against the original hostname.
  pub fn check_resolved_ip_deny(
    &mut self,
    desc: &ImportDescriptor,
  ) -> Result<(), PermissionDeniedError> {
    check_deny_only(self, desc)
  }

  /// Whether any deny rule is written as an IP address or subnet.
  ///
  /// Resolving a hostname to compare it against the deny list is only ever
  /// useful when such a rule exists, and resolving costs a DNS lookup on a
  /// path that otherwise touches the network zero times (a cached module), so
  /// callers use this to skip the lookup entirely for the common case of no
  /// address-based deny rules.
  pub fn has_ip_deny_rules(&self) -> bool {
    self.descriptors.iter().any(|item| match item {
      UnaryPermissionDesc::FlagDenied(ImportDescriptor(NetDescriptor(
        host,
        _,
      )))
      | UnaryPermissionDesc::FlagIgnored(ImportDescriptor(NetDescriptor(
        host,
        _,
      ))) => matches!(host, Host::Ip(_) | Host::IpSubnet(_)),
      _ => false,
    })
  }
}

impl UnaryPermission<EnvDescriptor> {
  pub fn query(&self, env: Option<&str>) -> PermissionState {
    self.query_desc(
      env
        .map(|env| EnvQueryDescriptor::new(Cow::Borrowed(env)))
        .as_ref(),
      AllowPartial::TreatAsPartialGranted,
    )
  }

  pub fn request(&mut self, env: Option<&str>) -> PermissionState {
    self.request_desc(
      env
        .map(|env| EnvQueryDescriptor::new(Cow::Borrowed(env)))
        .as_ref(),
    )
  }

  pub fn revoke(&mut self, env: Option<&str>) -> PermissionState {
    self.revoke_desc(
      env
        .map(|env| EnvQueryDescriptor::new(Cow::Borrowed(env)))
        .as_ref(),
    )
  }

  pub fn check(
    &mut self,
    env: &str,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      EnvQueryDescriptor::flag_name(),
      env
    );
    self.check_desc(
      Some(&EnvQueryDescriptor::new(Cow::Borrowed(env))),
      false,
      api_name,
    )
  }

  pub fn check_all(&mut self) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      EnvQueryDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, true, None)
  }
}

impl UnaryPermission<SysDescriptor> {
  pub fn query(&self, kind: Option<&SysDescriptor>) -> PermissionState {
    self.query_desc(kind, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(&mut self, kind: Option<&SysDescriptor>) -> PermissionState {
    self.request_desc(kind)
  }

  pub fn revoke(&mut self, kind: Option<&SysDescriptor>) -> PermissionState {
    self.revoke_desc(kind)
  }

  pub fn check(
    &mut self,
    kind: &SysDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      SysDescriptor::flag_name(),
      kind.display_name()
    );
    self.check_desc(Some(kind), false, api_name)
  }

  pub fn check_all(&mut self) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      SysDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, false, None)
  }
}

impl UnaryPermission<AllowRunDescriptor> {
  pub fn query(&self, cmd: Option<&RunQueryDescriptor>) -> PermissionState {
    self.query_desc(cmd, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(
    &mut self,
    cmd: Option<&RunQueryDescriptor>,
  ) -> PermissionState {
    self.request_desc(cmd)
  }

  pub fn revoke(
    &mut self,
    cmd: Option<&RunQueryDescriptor>,
  ) -> PermissionState {
    self.revoke_desc(cmd)
  }

  pub fn check(
    &mut self,
    cmd: &RunQueryDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    self.check_desc(Some(cmd), false, api_name)
  }

  pub fn check_all(
    &mut self,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    self.check_desc(None, false, api_name)
  }

  /// Queries without prompting
  pub fn query_all(&mut self, api_name: Option<&str>) -> bool {
    if self.is_allow_all() {
      return true;
    }
    let (result, _prompted, _is_allow_all) =
      self.query_desc(None, AllowPartial::TreatAsDenied).check(
        RunQueryDescriptor::flag_name(),
        api_name,
        || None,
        || None,
        /* prompt */ false,
      );
    result.is_ok()
  }
}

impl UnaryPermission<FfiDescriptor> {
  pub fn query(&self, path: Option<&FfiQueryDescriptor>) -> PermissionState {
    self.query_desc(path, AllowPartial::TreatAsPartialGranted)
  }

  pub fn request(
    &mut self,
    path: Option<&FfiQueryDescriptor>,
  ) -> PermissionState {
    self.request_desc(path)
  }

  pub fn revoke(
    &mut self,
    path: Option<&FfiQueryDescriptor>,
  ) -> PermissionState {
    self.revoke_desc(path)
  }

  pub fn check(
    &mut self,
    path: &FfiQueryDescriptor,
    api_name: Option<&str>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      FfiQueryDescriptor::flag_name(),
      path.display_name()
    );
    self.check_desc(Some(path), true, api_name)
  }

  pub fn check_partial(
    &mut self,
    path: Option<&FfiQueryDescriptor>,
  ) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      FfiQueryDescriptor::flag_name(),
      path.as_ref().map(|path| path.display_name())
    );
    self.check_desc(path, false, None)
  }

  pub fn check_all(&mut self) -> Result<(), PermissionDeniedError> {
    audit_and_skip_check_if_is_permission_fully_granted!(
      self,
      FfiQueryDescriptor::flag_name(),
      ()
    );
    self.check_desc(None, false, Some("all"))
  }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Permissions {
  // WARNING: update the methods below if ever adding anything here
  pub read: UnaryPermission<ReadDescriptor>,
  pub write: UnaryPermission<WriteDescriptor>,
  pub net: UnaryPermission<NetDescriptor>,
  pub env: UnaryPermission<EnvDescriptor>,
  pub sys: UnaryPermission<SysDescriptor>,
  pub run: UnaryPermission<AllowRunDescriptor>,
  pub ffi: UnaryPermission<FfiDescriptor>,
  pub import: UnaryPermission<ImportDescriptor>,
}

impl Permissions {
  pub fn all_granted(&self) -> bool {
    self.read.is_allow_all()
      && self.write.is_allow_all()
      && self.net.is_allow_all()
      && self.env.is_allow_all()
      && self.sys.is_allow_all()
      && self.run.is_allow_all()
      && self.ffi.is_allow_all()
      && self.import.is_allow_all()
  }

  fn disable_prompting(&mut self) {
    self.read.prompt = false;
    self.write.prompt = false;
    self.net.prompt = false;
    self.env.prompt = false;
    self.sys.prompt = false;
    self.run.prompt = false;
    self.ffi.prompt = false;
    self.import.prompt = false;
  }
}

#[derive(Clone, Debug, Eq, PartialEq, Default, Serialize, Deserialize)]
pub struct PermissionsOptions {
  pub allow_env: Option<Vec<String>>,
  pub deny_env: Option<Vec<String>>,
  pub ignore_env: Option<Vec<String>>,
  pub allow_net: Option<Vec<String>>,
  pub deny_net: Option<Vec<String>>,
  pub allow_ffi: Option<Vec<String>>,
  pub deny_ffi: Option<Vec<String>>,
  pub allow_read: Option<Vec<String>>,
  pub deny_read: Option<Vec<String>>,
  pub ignore_read: Option<Vec<String>>,
  pub allow_run: Option<Vec<String>>,
  pub deny_run: Option<Vec<String>>,
  pub allow_sys: Option<Vec<String>>,
  pub deny_sys: Option<Vec<String>>,
  pub allow_write: Option<Vec<String>>,
  pub deny_write: Option<Vec<String>>,
  pub allow_import: Option<Vec<String>>,
  pub deny_import: Option<Vec<String>>,
  pub prompt: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PermissionsFromOptionsError {
  #[error("{0}")]
  PathResolve(#[from] PathResolveError),
  #[error("{0}")]
  SysDescriptorParse(#[from] SysDescriptorParseError),
  #[error("{0}")]
  NetDescriptorParse(#[from] NetDescriptorParseError),
  #[error("{0}")]
  EnvDescriptorParse(#[from] EnvDescriptorParseError),
  #[error("{0}")]
  RunDescriptorParse(#[from] RunDescriptorParseError),
  #[error("Empty command name not allowed in --allow-run=...")]
  RunEmptyCommandName,
}

#[derive(Debug, thiserror::Error)]
pub enum NarrowPermissionsError {
  #[error(
    "{var} entry \"{entry}\" is not granted by the permissions this binary was compiled with"
  )]
  NotGranted { var: &'static str, entry: String },
  #[error("{var} entry \"{entry}\" is invalid: {message}")]
  InvalidEntry {
    var: &'static str,
    entry: String,
    message: String,
  },
  #[error("{var} is not valid unicode")]
  NotUnicode { var: &'static str },
  #[error(transparent)]
  Compiled(#[from] PermissionsFromOptionsError),
}

#[derive(Clone, Copy)]
enum NarrowKind {
  Net,
  Read,
  Write,
  Env,
  Run,
  Sys,
  Ffi,
  Import,
}

impl NarrowKind {
  const ALL: [NarrowKind; 8] = [
    NarrowKind::Net,
    NarrowKind::Read,
    NarrowKind::Write,
    NarrowKind::Env,
    NarrowKind::Run,
    NarrowKind::Sys,
    NarrowKind::Ffi,
    NarrowKind::Import,
  ];

  /// The permission's name, as in `--allow-<name>` and permissions objects.
  fn name(self) -> &'static str {
    match self {
      NarrowKind::Net => "net",
      NarrowKind::Read => "read",
      NarrowKind::Write => "write",
      NarrowKind::Env => "env",
      NarrowKind::Run => "run",
      NarrowKind::Sys => "sys",
      NarrowKind::Ffi => "ffi",
      NarrowKind::Import => "import",
    }
  }

  fn var(self) -> &'static str {
    match self {
      NarrowKind::Net => "ENDE_ALLOW_NET",
      NarrowKind::Read => "ENDE_ALLOW_READ",
      NarrowKind::Write => "ENDE_ALLOW_WRITE",
      NarrowKind::Env => "ENDE_ALLOW_ENV",
      NarrowKind::Run => "ENDE_ALLOW_RUN",
      NarrowKind::Sys => "ENDE_ALLOW_SYS",
      NarrowKind::Ffi => "ENDE_ALLOW_FFI",
      NarrowKind::Import => "ENDE_ALLOW_IMPORT",
    }
  }

  fn allow_list(
    self,
    opts: &mut PermissionsOptions,
  ) -> &mut Option<Vec<String>> {
    match self {
      NarrowKind::Net => &mut opts.allow_net,
      NarrowKind::Read => &mut opts.allow_read,
      NarrowKind::Write => &mut opts.allow_write,
      NarrowKind::Env => &mut opts.allow_env,
      NarrowKind::Run => &mut opts.allow_run,
      NarrowKind::Sys => &mut opts.allow_sys,
      NarrowKind::Ffi => &mut opts.allow_ffi,
      NarrowKind::Import => &mut opts.allow_import,
    }
  }

  /// Queries `compiled` for `entry`, parsed the same way as an allow list
  /// entry of this kind.
  fn query(
    self,
    compiled: &Permissions,
    parser: &dyn PermissionDescriptorParser,
    entry: &str,
  ) -> Result<PermissionState, String> {
    fn msg(err: impl fmt::Display) -> String {
      err.to_string()
    }
    if entry.is_empty() {
      return Err("empty entries are not allowed".to_string());
    }
    let path = || parser.parse_path_query(Cow::Borrowed(Path::new(entry)));
    Ok(match self {
      NarrowKind::Net => compiled
        .net
        .query(Some(&parser.parse_net_descriptor(entry).map_err(msg)?)),
      NarrowKind::Read => {
        compiled.read.query(Some(&path().map_err(msg)?.into_read()))
      }
      NarrowKind::Write => compiled
        .write
        .query(Some(&path().map_err(msg)?.into_write())),
      NarrowKind::Env => {
        parser.parse_env_descriptor(entry).map_err(msg)?;
        compiled.env.query(Some(entry))
      }
      NarrowKind::Run => match parser.parse_run_query(entry).map_err(msg)? {
        // Not found on this host's PATH: the entry is dropped when the
        // permissions are built, so it grants nothing and can't widen.
        RunQueryDescriptor::Name(_) => PermissionState::Granted,
        desc => compiled.run.query(Some(&desc)),
      },
      NarrowKind::Sys => compiled
        .sys
        .query(Some(&parser.parse_sys_descriptor(entry).map_err(msg)?)),
      NarrowKind::Ffi => {
        compiled.ffi.query(Some(&path().map_err(msg)?.into_ffi()))
      }
      NarrowKind::Import => compiled
        .import
        .query(Some(&parser.parse_import_descriptor(entry).map_err(msg)?)),
    })
  }
}

impl PermissionsOptions {
  /// Narrows the allow lists of a compiled binary's permissions with the
  /// `ENDE_ALLOW_*` environment variables, read through `get_env`.
  ///
  /// An unset variable keeps that kind's allow list. A set variable replaces
  /// it with its comma-separated entries, or with no access when empty. Every
  /// entry must already be granted by `self`, so access is never widened.
  pub fn narrow_from_env(
    &mut self,
    parser: &dyn PermissionDescriptorParser,
    get_env: impl Fn(&str) -> Option<std::ffi::OsString>,
  ) -> Result<(), NarrowPermissionsError> {
    let mut values = Vec::new();
    for kind in NarrowKind::ALL {
      if let Some(value) = get_env(kind.var()) {
        let value = value.into_string().map_err(|_| {
          NarrowPermissionsError::NotUnicode { var: kind.var() }
        })?;
        values.push((kind, value));
      }
    }
    if values.is_empty() {
      return Ok(());
    }

    let compiled =
      Permissions::from_options_without_unresolved_run_log(parser, self)?;
    let mut narrowed = Vec::with_capacity(values.len());
    for (kind, value) in values {
      // In `PermissionsOptions`, `None` is no access and `Some(vec![])` is
      // all access, so an empty value must map to `None`.
      if value.is_empty() {
        narrowed.push((kind, None));
        continue;
      }
      let mut entries: Vec<String> =
        value.split(',').map(ToString::to_string).collect();
      if matches!(kind, NarrowKind::Net) {
        entries = expand_bare_net_ports(entries);
      }
      for entry in &entries {
        let state =
          kind.query(&compiled, parser, entry).map_err(|message| {
            NarrowPermissionsError::InvalidEntry {
              var: kind.var(),
              entry: entry.clone(),
              message,
            }
          })?;
        if !matches!(
          state,
          PermissionState::Granted | PermissionState::GrantedPartial
        ) {
          return Err(NarrowPermissionsError::NotGranted {
            var: kind.var(),
            entry: entry.clone(),
          });
        }
      }
      narrowed.push((kind, Some(entries)));
    }
    // Only apply once every variable checked out.
    for (kind, allow_list) in narrowed {
      *kind.allow_list(self) = allow_list;
    }
    Ok(())
  }
}

/// Expands a bare port such as `:8080` like `--allow-net` does.
fn expand_bare_net_ports(entries: Vec<String>) -> Vec<String> {
  let mut out = Vec::with_capacity(entries.len());
  for entry in entries {
    if let Some(port) = entry.strip_prefix(':')
      && port.parse::<u16>().is_ok()
    {
      for host in ["0.0.0.0", "127.0.0.1", "localhost"] {
        out.push(format!("{host}:{port}"));
      }
    } else {
      out.push(entry);
    }
  }
  out
}

/// A permission an extension's manifest asks for that the app's grant does
/// not cover at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UngrantedPermission {
  /// The permission's name: `read`, `net`, ...
  pub name: &'static str,
  /// The entry asked for, or `None` when the manifest asks for the whole
  /// permission.
  pub entry: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum IntersectPermissionsError {
  #[error("{name} entry \"{entry}\" is invalid: {message}")]
  InvalidEntry {
    name: &'static str,
    entry: String,
    message: String,
  },
  #[error(transparent)]
  FromOptions(#[from] PermissionsFromOptionsError),
}

impl PermissionsOptions {
  /// The permissions both `self` (what was granted) and `requested` allow,
  /// per permission, for an extension that asks for `requested` and is
  /// granted `self`.
  ///
  /// Only allow lists are intersected. `self`'s deny and ignore lists are
  /// kept, so the grant's denials still apply; `requested`'s are ignored.
  /// An entry is kept when the other side allows all of it, so the narrower
  /// of two overlapping entries wins. Requested entries the grant allows none
  /// of are returned as ungranted. The result never prompts.
  pub fn intersect_requested(
    &self,
    requested: &PermissionsOptions,
    parser: &dyn PermissionDescriptorParser,
  ) -> Result<
    (PermissionsOptions, Vec<UngrantedPermission>),
    IntersectPermissionsError,
  > {
    #[derive(PartialEq)]
    enum Covered {
      All,
      Part,
      Nothing,
    }

    fn covered(
      kind: NarrowKind,
      permissions: &Permissions,
      parser: &dyn PermissionDescriptorParser,
      list: &[String],
      entry: &str,
    ) -> Result<Covered, IntersectPermissionsError> {
      let invalid = |message: String| IntersectPermissionsError::InvalidEntry {
        name: kind.name(),
        entry: entry.to_string(),
        message,
      };
      // A command that isn't on this host's PATH can't be compared by path,
      // so only the same name covers it.
      if matches!(kind, NarrowKind::Run)
        && let RunQueryDescriptor::Name(_) = parser
          .parse_run_query(entry)
          .map_err(|err| invalid(err.to_string()))?
      {
        return Ok(if list.iter().any(|item| item == entry) {
          Covered::All
        } else {
          Covered::Nothing
        });
      }
      Ok(
        match kind.query(permissions, parser, entry).map_err(invalid)? {
          PermissionState::Granted => Covered::All,
          PermissionState::GrantedPartial | PermissionState::DeniedPartial => {
            Covered::Part
          }
          PermissionState::Prompt
          | PermissionState::Denied
          | PermissionState::Ignored => Covered::Nothing,
        },
      )
    }

    let mut granted = self.clone();
    granted.prompt = false;
    let mut asked = PermissionsOptions::default();
    for kind in NarrowKind::ALL {
      *kind.allow_list(&mut asked) =
        kind.allow_list(&mut requested.clone()).take();
      if matches!(kind, NarrowKind::Net) {
        for options in [&mut granted, &mut asked] {
          if let Some(list) = kind.allow_list(options).take() {
            *kind.allow_list(options) = Some(expand_bare_net_ports(list));
          }
        }
      }
    }
    // Built on first use: lists that are all of a permission are never
    // parsed here, as `narrow_from_env` doesn't parse them either.
    let mut granted_permissions = None;
    let mut asked_permissions = None;

    let mut effective = granted.clone();
    let mut ungranted = Vec::new();
    for kind in NarrowKind::ALL {
      let name = kind.name();
      let granted_list = kind.allow_list(&mut granted).clone();
      let asked_list = kind.allow_list(&mut asked).clone();
      // `None` is no access and `Some(vec![])` is all access.
      *kind.allow_list(&mut effective) = match (granted_list, asked_list) {
        (_, None) => None,
        (None, Some(asked_list)) => {
          if asked_list.is_empty() {
            ungranted.push(UngrantedPermission { name, entry: None });
          }
          ungranted.extend(asked_list.into_iter().map(|entry| {
            UngrantedPermission {
              name,
              entry: Some(entry),
            }
          }));
          None
        }
        (Some(granted_list), Some(asked_list)) if granted_list.is_empty() => {
          Some(asked_list)
        }
        (Some(granted_list), Some(asked_list)) if asked_list.is_empty() => {
          Some(granted_list)
        }
        (Some(granted_list), Some(asked_list)) => {
          let granted_permissions = match &granted_permissions {
            Some(permissions) => permissions,
            None => granted_permissions.insert(
              Permissions::from_options_without_unresolved_run_log(
                parser, &granted,
              )?,
            ),
          };
          let mut list = Vec::new();
          for entry in &asked_list {
            match covered(
              kind,
              granted_permissions,
              parser,
              &granted_list,
              entry,
            )? {
              Covered::All => list.push(entry.clone()),
              Covered::Part => {}
              // A query of an entry doesn't report the narrower entries
              // granted inside it, so look the other way too: `/data` asked
              // and `/data/app` granted is part of what was asked for.
              Covered::Nothing => {
                let mut alone = PermissionsOptions::default();
                *kind.allow_list(&mut alone) = Some(vec![entry.clone()]);
                let alone =
                  Permissions::from_options_without_unresolved_run_log(
                    parser, &alone,
                  )?;
                let mut part = false;
                for granted_entry in &granted_list {
                  if covered(
                    kind,
                    &alone,
                    parser,
                    std::slice::from_ref(entry),
                    granted_entry,
                  )? == Covered::All
                  {
                    part = true;
                    break;
                  }
                }
                if !part {
                  ungranted.push(UngrantedPermission {
                    name,
                    entry: Some(entry.clone()),
                  });
                }
              }
            }
          }
          let asked_permissions = match &asked_permissions {
            Some(permissions) => permissions,
            None => asked_permissions.insert(
              Permissions::from_options_without_unresolved_run_log(
                parser, &asked,
              )?,
            ),
          };
          for entry in &granted_list {
            if !list.contains(entry)
              && covered(kind, asked_permissions, parser, &asked_list, entry)?
                == Covered::All
            {
              list.push(entry.clone());
            }
          }
          (!list.is_empty()).then_some(list)
        }
      };
    }
    effective.prompt = false;
    Ok((effective, ungranted))
  }
}

impl Permissions {
  pub fn new_unary_with_ignore<TAllow: AllowDescriptor>(
    allow_list: Option<Vec<TAllow>>,
    deny_list: Option<Vec<TAllow::DenyDesc>>,
    ignore_list: Option<Vec<TAllow::DenyDesc>>,
    prompt: bool,
  ) -> UnaryPermission<TAllow> {
    let mut descriptors = UnaryPermissionDescriptors::with_capacity(
      allow_list.as_ref().map(|v| v.len()).unwrap_or(0)
        + ignore_list.as_ref().map(|v| v.len()).unwrap_or(0)
        + deny_list.as_ref().map(|v| v.len()).unwrap_or(0),
    );
    let granted_global = global_from_option(allow_list.as_ref());
    let flag_denied_global = global_from_option(deny_list.as_ref());
    let flag_ignored_global = global_from_option(ignore_list.as_ref());
    for item in allow_list.unwrap_or_default() {
      descriptors.insert(UnaryPermissionDesc::Granted(item));
    }
    for item in deny_list.unwrap_or_default() {
      descriptors.insert(UnaryPermissionDesc::FlagDenied(item));
    }
    for item in ignore_list.unwrap_or_default() {
      descriptors.insert(UnaryPermissionDesc::FlagIgnored(item));
    }
    UnaryPermission::<TAllow> {
      granted_global,
      flag_denied_global,
      flag_ignored_global,
      descriptors,
      prompt,
      ..Default::default()
    }
  }

  pub fn new_unary<TAllow: AllowDescriptor>(
    allow_list: Option<Vec<TAllow>>,
    deny_list: Option<Vec<TAllow::DenyDesc>>,
    prompt: bool,
  ) -> UnaryPermission<TAllow> {
    Self::new_unary_with_ignore(allow_list, deny_list, None, prompt)
  }

  pub const fn new_all(allow_state: bool) -> UnitPermission {
    unit_permission_from_flag_bools(
      allow_state,
      false,
      "all",
      "all",
      false, // never prompt for all
    )
  }

  pub fn from_options(
    parser: &dyn PermissionDescriptorParser,
    opts: &PermissionsOptions,
  ) -> Result<Self, PermissionsFromOptionsError> {
    Self::from_options_inner(parser, opts, true)
  }

  /// Like [`Permissions::from_options`], but drops `allow_run` entries that
  /// cannot be resolved without logging them.
  ///
  /// For compiled binaries: their `--allow-run` list was chosen at compile
  /// time, so a program missing from the host's PATH is not a typo the user
  /// can fix, and the line would only be noise before the program's output.
  pub fn from_options_without_unresolved_run_log(
    parser: &dyn PermissionDescriptorParser,
    opts: &PermissionsOptions,
  ) -> Result<Self, PermissionsFromOptionsError> {
    Self::from_options_inner(parser, opts, false)
  }

  fn from_options_inner(
    parser: &dyn PermissionDescriptorParser,
    opts: &PermissionsOptions,
    log_unresolved_run: bool,
  ) -> Result<Self, PermissionsFromOptionsError> {
    fn resolve_allow_run(
      parser: &dyn PermissionDescriptorParser,
      allow_run: &[String],
      log_unresolved_run: bool,
    ) -> Result<Vec<AllowRunDescriptor>, PermissionsFromOptionsError> {
      let mut new_allow_run = Vec::with_capacity(allow_run.len());
      for unresolved in allow_run {
        if unresolved.is_empty() {
          return Err(PermissionsFromOptionsError::RunEmptyCommandName);
        }
        match parser.parse_allow_run_descriptor(unresolved)? {
          AllowRunDescriptorParseResult::Descriptor(descriptor) => {
            new_allow_run.push(descriptor);
          }
          AllowRunDescriptorParseResult::Unresolved(err) => {
            if !log_unresolved_run {
              continue;
            }
            log::info!(
              "{} Failed to resolve '{}' for allow-run: {}",
              colors::gray("Info"),
              unresolved,
              err
            );
          }
        }
      }
      Ok(new_allow_run)
    }

    fn parse_maybe_vec<T: Eq + PartialEq + Hash, E>(
      items: Option<&[String]>,
      parse: impl Fn(&str) -> Result<T, E>,
    ) -> Result<Option<Vec<T>>, PermissionsFromOptionsError>
    where
      PermissionsFromOptionsError: From<E>,
    {
      match items {
        Some(items) => Ok(Some(
          items
            .iter()
            .map(|item| parse(item))
            .collect::<Result<Vec<_>, _>>()?,
        )),
        None => Ok(None),
      }
    }

    let mut deny_write = parse_maybe_vec(opts.deny_write.as_deref(), |item| {
      parser.parse_write_descriptor(item)
    })?;
    let allow_run = opts
      .allow_run
      .as_ref()
      .and_then(|raw_allow_run| {
        match resolve_allow_run(parser, raw_allow_run, log_unresolved_run) {
          Ok(resolved_allow_run) => {
            if resolved_allow_run.is_empty() && !raw_allow_run.is_empty() {
              None // convert to no permissions if now empty
            } else {
              Some(Ok(resolved_allow_run))
            }
          }
          Err(err) => Some(Err(err)),
        }
      })
      .transpose()?;
    // add the allow_run list to deny_write
    if let Some(allow_run_vec) = &allow_run
      && !allow_run_vec.is_empty()
    {
      let deny_write = deny_write.get_or_insert_with(Default::default);
      deny_write.extend(
        allow_run_vec
          .iter()
          .map(|item| WriteDescriptor(item.0.clone())),
      );
    }
    // (Ende only.) Deny and ignore rules also match where they point at
    // start (see `PathDescriptor::real_at_start`).
    let deny_write = deny_write.map(|rules| {
      rules
        .into_iter()
        .map(|rule| WriteDescriptor(rule.0.with_real_at_start()))
        .collect::<Vec<_>>()
    });
    let read_rule = |text: &str| {
      parser
        .parse_read_descriptor(text)
        .map(|rule| ReadDescriptor(rule.0.with_real_at_start()))
    };

    Ok(Self {
      read: Permissions::new_unary_with_ignore(
        parse_maybe_vec(opts.allow_read.as_deref(), |item| {
          parser.parse_read_descriptor(item)
        })?,
        parse_maybe_vec(opts.deny_read.as_deref(), read_rule)?,
        parse_maybe_vec(opts.ignore_read.as_deref(), read_rule)?,
        opts.prompt,
      ),
      write: Permissions::new_unary(
        parse_maybe_vec(opts.allow_write.as_deref(), |item| {
          parser.parse_write_descriptor(item)
        })?,
        deny_write,
        opts.prompt,
      ),
      net: Permissions::new_unary(
        parse_maybe_vec(opts.allow_net.as_deref(), |item| {
          parser.parse_net_descriptor(item)
        })?,
        parse_maybe_vec(opts.deny_net.as_deref(), |item| {
          parser.parse_net_descriptor(item)
        })?,
        opts.prompt,
      ),
      env: Permissions::new_unary_with_ignore(
        parse_maybe_vec(opts.allow_env.as_deref(), |item| {
          parser.parse_env_descriptor(item)
        })?,
        parse_maybe_vec(opts.deny_env.as_deref(), |text| {
          parser.parse_env_descriptor(text)
        })?,
        parse_maybe_vec(opts.ignore_env.as_deref(), |text| {
          parser.parse_env_descriptor(text)
        })?,
        opts.prompt,
      ),
      sys: Permissions::new_unary(
        parse_maybe_vec(opts.allow_sys.as_deref(), |text| {
          parser.parse_sys_descriptor(text)
        })?,
        parse_maybe_vec(opts.deny_sys.as_deref(), |text| {
          parser.parse_sys_descriptor(text)
        })?,
        opts.prompt,
      ),
      run: Permissions::new_unary(
        allow_run,
        parse_maybe_vec(opts.deny_run.as_deref(), |text| {
          parser.parse_deny_run_descriptor(text)
        })?,
        opts.prompt,
      ),
      ffi: Permissions::new_unary(
        parse_maybe_vec(opts.allow_ffi.as_deref(), |text| {
          parser.parse_ffi_descriptor(text)
        })?,
        parse_maybe_vec(opts.deny_ffi.as_deref(), |text| {
          parser.parse_ffi_descriptor(text)
        })?,
        opts.prompt,
      ),
      import: Permissions::new_unary(
        parse_maybe_vec(opts.allow_import.as_deref(), |item| {
          parser.parse_import_descriptor(item)
        })?,
        parse_maybe_vec(opts.deny_import.as_deref(), |item| {
          parser.parse_import_descriptor(item)
        })?,
        opts.prompt,
      ),
    })
  }

  /// Create a set of permissions that explicitly allow everything.
  pub fn allow_all() -> Self {
    Self {
      read: UnaryPermission::allow_all(),
      write: UnaryPermission::allow_all(),
      net: UnaryPermission::allow_all(),
      env: UnaryPermission::allow_all(),
      sys: UnaryPermission::allow_all(),
      run: UnaryPermission::allow_all(),
      ffi: UnaryPermission::allow_all(),
      import: UnaryPermission::allow_all(),
    }
  }

  /// Create a set of permissions that enable nothing, but will allow prompting.
  pub fn none_with_prompt() -> Self {
    Self::none(true)
  }

  /// Create a set of permissions that enable nothing, and will not allow prompting.
  pub fn none_without_prompt() -> Self {
    Self::none(false)
  }

  fn none(prompt: bool) -> Self {
    Self {
      read: Permissions::new_unary(None, None, prompt),
      write: Permissions::new_unary(None, None, prompt),
      net: Permissions::new_unary(None, None, prompt),
      env: Permissions::new_unary(None, None, prompt),
      sys: Permissions::new_unary(None, None, prompt),
      run: Permissions::new_unary(None, None, prompt),
      ffi: Permissions::new_unary(None, None, prompt),
      import: Permissions::new_unary(None, None, prompt),
    }
  }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CheckSpecifierKind {
  Static,
  Dynamic,
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum ChildPermissionError {
  #[class("NotCapable")]
  #[error("Can't escalate parent thread permissions")]
  Escalation,
  #[class(inherit)]
  #[error("{0}")]
  PathResolve(#[from] PathResolveError),
  #[class(uri)]
  #[error("{0}")]
  NetDescriptorParse(#[from] NetDescriptorParseError),
  #[class(generic)]
  #[error("{0}")]
  EnvDescriptorParse(#[from] EnvDescriptorParseError),
  #[class(inherit)]
  #[error("{0}")]
  SysDescriptorParse(#[from] SysDescriptorParseError),
  #[class(inherit)]
  #[error("{0}")]
  RunDescriptorParse(#[from] RunDescriptorParseError),
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum PermissionCheckError {
  #[class(inherit)]
  #[error(transparent)]
  PermissionDenied(#[from] PermissionDeniedError),
  #[class(uri)]
  #[error("Invalid file path.\n  Specifier: {0}")]
  InvalidFilePath(Url),
  #[class(inherit)]
  #[error(transparent)]
  NetDescriptorForUrlParse(#[from] NetDescriptorFromUrlParseError),
  #[class(inherit)]
  #[error(transparent)]
  SysDescriptorParse(#[from] SysDescriptorParseError),
  #[class(inherit)]
  #[error(transparent)]
  PathResolve(#[from] PathResolveError),
  #[class(uri)]
  #[error(transparent)]
  HostParse(#[from] HostParseError),
  #[class(inherit)]
  #[error(transparent)]
  Io(std::io::Error),
}

fn ignored_to_not_found(err: PermissionDeniedError) -> PermissionCheckError {
  #[cfg(target_arch = "wasm32")]
  fn not_found() -> std::io::Error {
    std::io::Error::new(
      std::io::ErrorKind::NotFound,
      "No such file or directory (os error 2)",
    )
  }

  #[cfg(all(not(windows), not(target_arch = "wasm32")))]
  fn not_found() -> std::io::Error {
    std::io::Error::from_raw_os_error(libc::ENOENT)
  }

  #[cfg(windows)]
  fn not_found() -> std::io::Error {
    std::io::Error::from_raw_os_error(
      windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND as i32,
    )
  }

  if err.state == PermissionState::Ignored {
    PermissionCheckError::Io(not_found())
  } else {
    PermissionCheckError::PermissionDenied(err)
  }
}

impl PermissionCheckError {
  pub fn kind(&self) -> std::io::ErrorKind {
    match self {
      PermissionCheckError::PermissionDenied(_) => std::io::ErrorKind::Other,
      PermissionCheckError::InvalidFilePath(_) => std::io::ErrorKind::Other,
      PermissionCheckError::NetDescriptorForUrlParse(_)
      | PermissionCheckError::HostParse(_)
      | PermissionCheckError::SysDescriptorParse(_) => {
        std::io::ErrorKind::Other
      }
      PermissionCheckError::PathResolve(e) => e.kind(),
      PermissionCheckError::Io(e) => e.kind(),
    }
  }

  pub fn into_io_error(self) -> std::io::Error {
    match self {
      Self::PermissionDenied(_)
      | Self::InvalidFilePath(_)
      | Self::NetDescriptorForUrlParse(_)
      | Self::SysDescriptorParse(_)
      | Self::HostParse(_) => {
        std::io::Error::new(self.kind(), format!("{}", self))
      }
      Self::PathResolve(e) => e.into_io_error(),
      Self::Io(e) => e,
    }
  }
}

/// Addresses a host resolved to, keyed by the host and port asked about.
type ResolvedHostsCache = Arc<Mutex<HashMap<(String, u16), Vec<IpAddr>>>>;

/// (Ende only.) How a [`PermissionsContainer`] checks `file:` imports.
#[derive(Clone, Debug, Default)]
struct FileImports {
  /// Against the file they resolve to through symlinks (see
  /// [`PermissionsContainer::with_import_symlinks_resolved`]).
  resolve_symlinks: bool,
  /// Why one it denies can't be allowed, for the loader of an extension's
  /// graph (see [`PermissionsContainer::with_import_scope`]).
  scope: Option<String>,
}

/// Wrapper struct for `Permissions` that can be shared across threads.
///
/// We need a way to have internal mutability for permissions as they might get
/// passed to a future that will prompt the user for permission (and in such
/// case might need to be mutated). Also for the Web Worker API we need a way
/// to send permissions to a new thread.
#[derive(Clone, Debug)]
pub struct PermissionsContainer {
  descriptor_parser: Arc<dyn PermissionDescriptorParser>,
  inner: Arc<Mutex<Permissions>>,
  /// Hosts already resolved for the import deny check. See
  /// [`PermissionsContainer::resolve_host`].
  resolved_import_hosts: ResolvedHostsCache,
  /// How `check_specifier` checks `file:` imports, when not as upstream
  /// does. Behind one pointer, `None` for most containers, so the
  /// container, held in many futures, stays small.
  file_imports: Option<Arc<FileImports>>,
  /// For a sandbox's container, the app's live permissions, which every
  /// check must pass too (see [`PermissionsContainer::chained_to`]).
  app: Option<AppPermissions>,
  /// For a sandbox whose packages declare manifests, what explains a denial
  /// they cause (see [`PermissionsContainer::with_manifest_narrowing`]).
  manifests: Option<Arc<ManifestNarrowing>>,
}

/// What a sandbox's grant allows before its packages' manifests narrow it,
/// and what each manifest leaves, so that a denial a manifest causes says
/// so instead of pointing at the grant.
#[derive(Clone, Debug)]
pub struct ManifestNarrowing {
  grant: PermissionsContainer,
  /// Each entry that declares a manifest, by name, with the grant ∩ its
  /// manifest.
  manifests: Vec<(String, PermissionsContainer)>,
}

impl ManifestNarrowing {
  pub fn new(
    grant: PermissionsContainer,
    manifests: Vec<(String, PermissionsContainer)>,
  ) -> Self {
    Self { grant, manifests }
  }
}

/// The app's permissions as a sandbox sees them: the container the app's
/// main thread currently checks against. `ende test` and `ende bench` swap
/// that container while a test or bench narrows its permissions, and update
/// this too, so a sandbox is narrowed with it.
///
/// For a nested sandbox (a rule's package imported from inside another
/// rule's sandbox), what it is chained to is the enclosing sandbox's
/// container instead, itself chained to the app's (see
/// [`AppPermissions::enclosing`]).
#[derive(Clone, Debug)]
pub struct AppPermissions {
  container: Arc<Mutex<PermissionsContainer>>,
  /// The rule of the enclosing sandbox, when this is a sandbox's container
  /// rather than the app's.
  enclosing: Option<String>,
}

impl AppPermissions {
  pub fn new(container: PermissionsContainer) -> Self {
    Self {
      container: Arc::new(Mutex::new(container)),
      enclosing: None,
    }
  }

  /// The permissions of the sandbox of `rule`, `container`, as a sandbox
  /// nested in it sees them: every check of the nested sandbox must pass
  /// them too, so it never gets more than the sandbox that imports it.
  pub fn enclosing(container: PermissionsContainer, rule: String) -> Self {
    Self {
      container: Arc::new(Mutex::new(container)),
      enclosing: Some(rule),
    }
  }

  /// Makes `container` what sandboxes check against from now on.
  pub fn set(&self, container: PermissionsContainer) {
    *self.container.lock() = container;
  }

  fn current(&self) -> PermissionsContainer {
    self.container.lock().clone()
  }

  /// The app's own permissions at the top of this chain.
  fn top(&self) -> AppPermissions {
    let mut app = self.clone();
    while let Some(next) = app.current().app {
      app = next;
    }
    app
  }
}

/// The permissions an `Ende.Root` was opened with: the container of the
/// thread that opened it (see [`PermissionsContainer::handle_authority`]).
/// A root carries them when it is transferred, but only a sandbox's thread
/// uses them (see [`PermissionsContainer::through_handle`]); everywhere
/// else, extensions included, a root carries no authority.
#[derive(Clone, Debug)]
pub struct HandleAuthority(PermissionsContainer);

/// Folders and files a labelled thread wrote through a root that carried
/// its opener's authority, folded: grow-only, and no code loads at or under
/// one (see [`check_code_load`]), as from a folder a sandbox's grant may
/// write.
static HANDLE_WRITES: std::sync::Mutex<
  Option<std::collections::HashSet<FoldedPath>>,
> = std::sync::Mutex::new(None);

fn handle_writes()
-> std::sync::MutexGuard<'static, Option<std::collections::HashSet<FoldedPath>>>
{
  match HANDLE_WRITES.lock() {
    Ok(writes) => writes,
    Err(poisoned) => poisoned.into_inner(),
  }
}

fn record_handle_write(path: &Path) {
  let forms = [absolute_path(path), resolve_write_path(path)]
    .into_iter()
    .flatten()
    .map(|path| fold_path(&path));
  handle_writes().get_or_insert_default().extend(forms);
}

/// Whether one of `forms` (a module's folded paths) is at or under a path
/// written through a root.
fn written_through_handle(forms: &[FoldedPath]) -> bool {
  let writes = handle_writes();
  let Some(writes) = writes.as_ref() else {
    return false;
  };
  forms
    .iter()
    .any(|path| (1..=path.len()).any(|len| writes.contains(&path[..len])))
}

/// How a sandbox checks an operation through a root it was passed (see
/// [`PermissionsContainer::through_handle`]).
pub struct HandleChecks {
  /// The root opener's container, chained to the app's own permissions.
  opener: PermissionsContainer,
  /// The sandbox's own container, for the paths no sandbox may write.
  sandbox: PermissionsContainer,
}

impl HandleChecks {
  /// As [`PermissionsContainer::check_open`], against the root's opener.
  pub fn check_open<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if access_kind.is_write() {
      self.check_not_protected(&path, false)?;
    }
    let checked = self
      .opener
      .check_open(path.clone(), access_kind, api_name)
      .map_err(handle_denial)?;
    if access_kind.is_write() {
      record_handle_write(&path);
    }
    Ok(checked)
  }

  /// As [`PermissionsContainer::check_read`] (strict: a denied read path
  /// inside `path` denies it too), against the root's opener.
  pub fn check_read<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self
      .opener
      .check_read(path, api_name)
      .map_err(handle_denial)
  }

  /// As [`PermissionsContainer::check_write`] (strict: a denied path inside
  /// `path` denies it too), against the root's opener.
  pub fn check_write<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self.check_not_protected(&path, true)?;
    let checked = self
      .opener
      .check_write(path.clone(), api_name)
      .map_err(handle_denial)?;
    record_handle_write(&path);
    Ok(checked)
  }

  /// A path the sandbox's own container denies outright (not merely
  /// doesn't grant) stays denied through a root: its deny list holds what
  /// no sandbox may write (the app's config, lockfile, vendor folder,
  /// module cache and local modules) and the grant's own deny entries.
  fn check_not_protected(
    &self,
    path: &Path,
    strict: bool,
  ) -> Result<(), PermissionCheckError> {
    let state = self
      .sandbox
      .own_query_write(Some(&path.to_string_lossy()))?;
    let denied = match state {
      PermissionState::Denied => true,
      PermissionState::DeniedPartial => strict,
      _ => false,
    };
    if !denied {
      return Ok(());
    }
    let rule = current_sandbox_label().unwrap_or_default();
    let access = format!("write access to \"{}\"", path.display());
    Err(PermissionCheckError::PermissionDenied(
      PermissionDeniedError {
        custom_message: Some(format!(
          "{rule}: Requires {access} through an Ende.Root, which is denied to this sandbox whatever the root allows: by a deny list in isolate[\"{rule}\"].permissions, or because no sandbox may write the app's config, lockfile, vendor folder, module cache or code"
        )),
        access,
        name: "write",
        state: PermissionState::Denied,
      },
    ))
  }
}

/// A denial of the root opener's own check names the root: the sandbox's
/// grant has nothing to do with it.
fn handle_denial(err: PermissionCheckError) -> PermissionCheckError {
  match err {
    PermissionCheckError::PermissionDenied(mut err)
      if err.custom_message.is_none() =>
    {
      let rule = current_sandbox_label().unwrap_or_default();
      err.custom_message = Some(match err.state {
        PermissionState::Denied | PermissionState::DeniedPartial => format!(
          "{rule}: Requires {} through an Ende.Root, which is denied to the code that opened the root. A root carries its opener's permissions and never more",
          err.access
        ),
        _ => format!(
          "{rule}: Requires {} through an Ende.Root, which the code that opened the root isn't allowed (any more). A root carries its opener's permissions and never more; {}",
          err.access,
          format_permission_error(err.name)
        ),
      });
      PermissionCheckError::PermissionDenied(err)
    }
    err => err,
  }
}

/// Restores [`IN_APP_CHECK`] when the app's check on a sandbox's behalf
/// ends.
struct AppCheckGuard(bool);

impl AppCheckGuard {
  fn enter() -> Self {
    Self(IN_APP_CHECK.with(|cell| cell.replace(true)))
  }
}

impl Drop for AppCheckGuard {
  fn drop(&mut self) {
    let previous = self.0;
    IN_APP_CHECK.with(|cell| cell.set(previous));
  }
}

impl PermissionsContainer {
  pub fn new(
    descriptor_parser: Arc<dyn PermissionDescriptorParser>,
    perms: Permissions,
  ) -> Self {
    Self {
      descriptor_parser,
      inner: Arc::new(Mutex::new(perms)),
      resolved_import_hosts: Default::default(),
      file_imports: None,
      app: None,
      manifests: None,
    }
  }

  /// For a sandbox's container: a denial its grant would allow, but its
  /// packages' manifests don't, names the manifests that withhold it.
  pub fn with_manifest_narrowing(
    mut self,
    narrowing: ManifestNarrowing,
  ) -> Self {
    self.manifests = Some(Arc::new(narrowing));
    self
  }

  /// `own`, the result of one of this container's own checks, with the
  /// denial explained when this sandbox's manifests cause it: `recheck`
  /// runs the same check against another container.
  #[inline(always)]
  fn explained<T>(
    &self,
    own: Result<T, PermissionCheckError>,
    recheck: impl Fn(&mut PermissionsContainer) -> bool,
  ) -> Result<T, PermissionCheckError> {
    let Err(PermissionCheckError::PermissionDenied(mut err)) = own else {
      return own;
    };
    // Checked on behalf of a sandbox nested in this one: the denial is
    // worded for that sandbox (see `check_app`).
    if in_app_check() {
      return Err(PermissionCheckError::PermissionDenied(err));
    }
    if let Some(narrowing) = &self.manifests
      && err.custom_message.is_none()
      && !matches!(
        err.state,
        PermissionState::Denied | PermissionState::DeniedPartial
      )
      && recheck(&mut narrowing.grant.clone())
    {
      let withholding = narrowing
        .manifests
        .iter()
        .filter(|(_, manifest)| !recheck(&mut manifest.clone()))
        .map(|(entry, _)| entry.as_str())
        .collect::<Vec<_>>();
      if !withholding.is_empty() {
        err.custom_message =
          Some(sandbox_manifest_denied_message(&err.access, &withholding));
      }
    }
    Err(PermissionCheckError::PermissionDenied(err))
  }

  /// Chains a sandbox's container to the app's: every check must then pass
  /// both this container (the sandbox's grant) and the app's current one,
  /// so the app's later revokes, its deny rules and its broker still narrow
  /// the sandbox, and nothing the app lacks gets through. The app's
  /// container is only checked and queried, never prompted (sandbox threads
  /// don't prompt) or revoked: revoking in a sandbox narrows only the
  /// sandbox. Workers the sandbox starts inherit the chain.
  pub fn chained_to(mut self, app: AppPermissions) -> Self {
    self.app = Some(app);
    self
  }

  /// For a sandbox's container, the app's container it is chained to, as it
  /// is now. A sandbox's loader fetches the sandbox's own static code with
  /// it, as the app fetched the rest of its graph.
  pub fn chained_app(&self) -> Option<PermissionsContainer> {
    self.app.as_ref().map(AppPermissions::current)
  }

  /// For a sandbox's container, the app's permissions it is chained to, to
  /// chain another of the sandbox's containers to.
  pub fn app_permissions(&self) -> Option<AppPermissions> {
    self.app.clone()
  }

  /// For a sandbox's container, the app's own container at the top of its
  /// chain, as it is now: for a nested sandbox, past the sandboxes that
  /// enclose it.
  pub fn top_app(&self) -> Option<PermissionsContainer> {
    self.app.as_ref().map(|app| app.top().current())
  }

  /// For a nested sandbox's container, the rules of the sandboxes it is
  /// nested in, innermost first.
  pub fn enclosing_sandboxes(&self) -> Vec<String> {
    let mut rules = Vec::new();
    let mut app = self.app.clone();
    while let Some(current) = app {
      if let Some(rule) = &current.enclosing {
        rules.push(rule.clone());
      }
      app = current.current().app;
    }
    rules
  }

  /// What a root opened under this container carries (see
  /// [`HandleAuthority`]).
  pub fn handle_authority(&self) -> HandleAuthority {
    HandleAuthority(self.clone())
  }

  /// How an operation through a root that carries `authority` is checked
  /// on this thread: on a sandbox's thread, against the root's opener
  /// rather than this sandbox's grant, chained to the app's own current
  /// permissions, so the app's deny rules and revokes still apply and a
  /// root never gets more than the app (whoever opened it). `None`
  /// anywhere else (the app, its workers, an extension): there a root
  /// carries no authority, and this container decides. (Ende only: Deno
  /// has no sandboxes.)
  pub fn through_handle(
    &self,
    authority: &HandleAuthority,
  ) -> Option<HandleChecks> {
    current_sandbox_label()?;
    let mut opener = authority.0.clone();
    // Its manifests explain denials of its own sandbox's code, not of a
    // root it opened.
    opener.manifests = None;
    if opener.app.is_none() {
      opener.app = self.app.as_ref().map(AppPermissions::top);
    }
    Some(HandleChecks {
      opener,
      sandbox: self.clone(),
    })
  }

  /// Runs `check` against the app's container, if this one is chained to
  /// it. A denial there names the sandbox's rule and says the app lacks it.
  #[inline(always)]
  fn check_app<T>(
    &self,
    check: impl FnOnce(&mut PermissionsContainer) -> Result<T, PermissionCheckError>,
  ) -> Result<(), PermissionCheckError> {
    let Some(app) = &self.app else {
      return Ok(());
    };
    let enclosing = app.enclosing.as_deref();
    let mut app = app.current();
    let _guard = AppCheckGuard::enter();
    check(&mut app).map(|_| ()).map_err(|err| match err {
      PermissionCheckError::PermissionDenied(mut err) => {
        if err.custom_message.is_none() {
          err.custom_message = Some(match enclosing {
            Some(outer) => {
              sandbox_enclosing_denied_message(&err.access, err.name, outer)
            }
            None => sandbox_app_denied_message(&err.access, err.name),
          });
        }
        PermissionCheckError::PermissionDenied(err)
      }
      err => err,
    })
  }

  /// The state a sandbox sees for a query: the narrower of its own and the
  /// app's (prompting counts as denied on the app's side, since a sandbox
  /// never prompts).
  fn query_app<E>(
    &self,
    own: PermissionState,
    query: impl FnOnce(&PermissionsContainer) -> Result<PermissionState, E>,
  ) -> Result<PermissionState, E> {
    let Some(app) = &self.app else {
      return Ok(own);
    };
    /// How little a state allows: the higher, the narrower.
    fn narrowness(state: PermissionState) -> u8 {
      match state {
        PermissionState::Granted => 0,
        PermissionState::GrantedPartial => 1,
        PermissionState::Prompt => 2,
        PermissionState::DeniedPartial => 3,
        PermissionState::Denied | PermissionState::Ignored => 4,
      }
    }
    let app = match query(&app.current())? {
      PermissionState::Prompt => PermissionState::Denied,
      state => state,
    };
    Ok(if narrowness(app) > narrowness(own) {
      app
    } else {
      own
    })
  }

  /// Checks `file:` imports against the file they resolve to through
  /// symlinks rather than the path as written. Used for the loader of an
  /// extension's graph (`extension:@scope/name`), which may read only its
  /// own directory: a link inside that directory must not reach outside it.
  /// (Ordinary permission checks keep upstream's as-written semantics.)
  pub fn with_import_symlinks_resolved(mut self) -> Self {
    Arc::make_mut(self.file_imports.get_or_insert_with(Default::default))
      .resolve_symlinks = true;
    self
  }

  /// (Ende only.) Words a denied `file:` import as `{why}, so it can't
  /// import "<path>"` instead of naming a flag: for the loader of an
  /// extension's graph, whose imports no grant or flag can widen.
  pub fn with_import_scope(mut self, why: String) -> Self {
    Arc::make_mut(self.file_imports.get_or_insert_with(Default::default))
      .scope = Some(why);
    self
  }

  pub fn deep_clone(&self) -> PermissionsContainer {
    Self {
      descriptor_parser: self.descriptor_parser.clone(),
      inner: Arc::new(Mutex::new(self.inner.lock().clone())),
      resolved_import_hosts: Default::default(),
      file_imports: self.file_imports.clone(),
      app: self.app.clone(),
      manifests: self.manifests.clone(),
    }
  }

  /// Creates an independent snapshot with user prompting disabled.
  ///
  /// Existing grants and denials are preserved, but the snapshot does not
  /// observe later permission changes. Permission brokers are still consulted
  /// when the snapshot is checked.
  pub fn deep_clone_without_prompt(&self) -> PermissionsContainer {
    let mut permissions = self.inner.lock().clone();
    permissions.disable_prompting();
    Self {
      descriptor_parser: self.descriptor_parser.clone(),
      inner: Arc::new(Mutex::new(permissions)),
      resolved_import_hosts: Default::default(),
      file_imports: self.file_imports.clone(),
      app: self.app.clone(),
      manifests: self.manifests.clone(),
    }
  }

  pub fn allow_all(
    descriptor_parser: Arc<dyn PermissionDescriptorParser>,
  ) -> Self {
    Self::new(descriptor_parser, Permissions::allow_all())
  }

  pub fn create_child_permissions(
    &self,
    child_permissions_arg: ChildPermissionsArg,
  ) -> Result<PermissionsContainer, ChildPermissionError> {
    let mut worker_perms = Permissions::none_without_prompt();

    let mut inner = self.inner.lock();

    // WARNING: When adding a permission here, ensure it is handled
    // in the worker_perms.all block above
    worker_perms.read = inner.read.create_child_permissions(
      child_permissions_arg.read,
      |text| {
        Ok::<_, PathResolveError>(Some(
          self.descriptor_parser.parse_read_descriptor(text)?,
        ))
      },
    )?;
    worker_perms.write = inner.write.create_child_permissions(
      child_permissions_arg.write,
      |text| {
        Ok::<_, PathResolveError>(Some(
          self.descriptor_parser.parse_write_descriptor(text)?,
        ))
      },
    )?;
    worker_perms.import = inner.import.create_child_permissions(
      child_permissions_arg.import,
      |text| {
        Ok::<_, NetDescriptorParseError>(Some(
          self.descriptor_parser.parse_import_descriptor(text)?,
        ))
      },
    )?;
    worker_perms.net = inner.net.create_child_permissions(
      child_permissions_arg.net,
      |text| {
        Ok::<_, NetDescriptorParseError>(Some(
          self.descriptor_parser.parse_net_descriptor(text)?,
        ))
      },
    )?;
    worker_perms.env = inner.env.create_child_permissions(
      child_permissions_arg.env,
      |text| {
        Ok::<_, EnvDescriptorParseError>(Some(
          self.descriptor_parser.parse_env_descriptor(text)?,
        ))
      },
    )?;
    worker_perms.sys = inner.sys.create_child_permissions(
      child_permissions_arg.sys,
      |text| {
        Ok::<_, SysDescriptorParseError>(Some(
          self.descriptor_parser.parse_sys_descriptor(text)?,
        ))
      },
    )?;
    worker_perms.run = inner.run.create_child_permissions(
      child_permissions_arg.run,
      |text| match self.descriptor_parser.parse_allow_run_descriptor(text)? {
        AllowRunDescriptorParseResult::Unresolved(_) => {
          Ok::<_, RunDescriptorParseError>(None)
        }
        AllowRunDescriptorParseResult::Descriptor(desc) => Ok(Some(desc)),
      },
    )?;
    worker_perms.ffi = inner.ffi.create_child_permissions(
      child_permissions_arg.ffi,
      |text| {
        Ok::<_, PathResolveError>(Some(
          self.descriptor_parser.parse_ffi_descriptor(text)?,
        ))
      },
    )?;

    // A worker started in a sandbox stays chained to the app.
    let mut child =
      PermissionsContainer::new(self.descriptor_parser.clone(), worker_perms);
    child.app = self.app.clone();
    child.file_imports = self.file_imports.clone();
    Ok(child)
  }

  /// `resolved`: the file's path as imported and where it really is, when
  /// that was resolved once for the read the check gates (see
  /// [`Self::check_file_import`]): rules then match that path instead of
  /// resolving it again.
  #[inline(always)]
  fn own_check_specifier(
    &self,
    specifier: &Url,
    kind: CheckSpecifierKind,
    resolved: Option<ResolvedImport<'_>>,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    match specifier.scheme() {
      "file" => {
        if inner.read.is_allow_all() {
          if kind != CheckSpecifierKind::Static {
            write_audit(ReadQueryDescriptor::flag_name(), specifier);
          }

          return Ok(());
        }
        if kind == CheckSpecifierKind::Static {
          // (Ende only.) A static import needs no grant, but it still reads
          // the file, so a rule naming the path (`--deny-read=<path>`,
          // `--ignore-read=<path>`, a denied prompt) refuses it, code or
          // data. A bare `--deny-read` keeps upstream's behaviour: without
          // it no local program could load its own code.
          let desc = match resolved {
            Some(resolved) => resolved.descriptor(&inner.read),
            None => PathQueryDescriptor::new_known_absolute(Cow::Owned(
              url_to_file_path(specifier).map_err(|_| {
                PermissionCheckError::InvalidFilePath(specifier.clone())
              })?,
            )),
          }
          .into_read();
          return match inner.read.query_allowed_desc_for_exact_match(
            Some(&desc),
            AllowPartial::TreatAsGranted,
          ) {
            Some(
              state @ (PermissionState::Denied | PermissionState::Ignored),
            ) => Err(ignored_to_not_found(
              PermissionState::permission_denied_error(
                ReadQueryDescriptor::flag_name(),
                Some(&format_display_name(desc.display_name())),
                state,
              ),
            )),
            _ => Ok(()),
          };
        }

        match url_to_file_path(specifier) {
          Ok(path) => {
            let file_imports = self.file_imports.as_deref();
            let resolve_symlinks =
              file_imports.is_some_and(|imports| imports.resolve_symlinks);
            let path: Cow<'_, Path> = if resolve_symlinks {
              // The file the import will actually read, not the link.
              Cow::Owned(match resolved {
                Some(resolved) => resolved.real.to_path_buf(),
                None => self
                  .descriptor_parser
                  .parse_special_file_descriptor(
                    PathQueryDescriptor::new_known_absolute(Cow::Owned(path)),
                  )?
                  .path
                  .into_owned(),
              })
            } else {
              Cow::Owned(path)
            };
            // a file: specifier will always go to absolute
            let desc = match resolved {
              Some(resolved) if !resolve_symlinks => {
                resolved.descriptor(&inner.read)
              }
              _ => PathQueryDescriptor::new_known_absolute(path.clone()),
            };
            inner
              .read
              .check(&desc.into_read(), Some("import()"))
              .map_err(ignored_to_not_found)
              .map_err(|err| {
                match (file_imports.and_then(|i| i.scope.as_ref()), err) {
                  (
                    Some(why),
                    PermissionCheckError::PermissionDenied(mut denied),
                  ) => {
                    denied.custom_message = Some(format!(
                      "{why}, so it can't import \"{}\"",
                      path.display()
                    ));
                    PermissionCheckError::PermissionDenied(denied)
                  }
                  (_, err) => err,
                }
              })
          }
          Err(_) => {
            Err(PermissionCheckError::InvalidFilePath(specifier.clone()))
          }
        }
      }
      "data" => Ok(()),
      "blob" => Ok(()),
      _ => {
        if inner.import.is_allow_all() {
          write_audit(ImportDescriptor::flag_name(), specifier);

          return Ok(()); // avoid allocation below
        }

        let desc = self
          .descriptor_parser
          .parse_import_descriptor_from_url(specifier)?;
        inner.import.check(&desc, Some("import()"))?;
        drop(inner); // the resolved check takes the lock itself, around a DNS lookup
        self.check_import_resolved_host(specifier)
      }
    }
  }

  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  #[inline(always)]
  pub fn check_open<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self.check_open_with_requested(path, access_kind, None, api_name)
  }

  /// As `check_open()`, but permission error messages will anonymize the path
  /// by replacing it with the given `display`.
  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  #[inline(always)]
  pub fn check_open_blind<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    display: &str,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self.check_open_with_requested(path, access_kind, Some(display), api_name)
  }

  /// `resolved`: where the path was already resolved to for this operation
  /// (by a sandbox's own check, for the app's), so it isn't resolved again.
  /// `strict`: see [`Self::check_open_strict`].
  #[inline(always)]
  fn own_check_open_with_requested<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    blind_requested: Option<&str>,
    api_name: Option<&str>,
    resolved: Option<&Path>,
    strict: bool,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if self.inner.lock().all_granted() {
      write_audit(ReadQueryDescriptor::flag_name(), &path);
      write_audit(WriteQueryDescriptor::flag_name(), &path);
      return Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: None,
        },
        canonicalized: false,
      });
    }
    let path_descriptor =
      self.descriptor_parser.parse_path_query(path.clone())?;
    let mut path_descriptor = match blind_requested {
      Some(display) => path_descriptor.with_requested(format!("<{}>", display)),
      None => path_descriptor,
    };
    // (Ende only.) Resolve symlinks once, outside the lock (a hung file
    // system mustn't block every check): deny rules match the path the
    // operation gets, and the special-file guard below checks it too.
    // Resolving again after the check let a symlink swapped in between
    // steer the operation past a deny rule. No-follow operations act on the
    // path as written, except the leaf kinds, whose folder is resolved.
    // On a resolve error the rules resolve the path themselves, so a denial
    // still wins over that error.
    let special_path = if access_kind.is_no_follow() && !access_kind.is_leaf() {
      None
    } else {
      let special_path = match resolved {
        Some(real) => Ok(SpecialFilePathQueryDescriptor::resolved_as(
          path_descriptor.clone(),
          real,
        )),
        None if access_kind.is_leaf() => {
          self.parse_leaf_descriptor(path_descriptor.clone())
        }
        None => self
          .descriptor_parser
          .parse_special_file_descriptor(path_descriptor.clone()),
      };
      if let Ok(special_path) = &special_path {
        path_descriptor.real = special_path.real_for_match();
        path_descriptor.real_keeps_leaf = access_kind.is_leaf();
      }
      Some(special_path)
    };
    let path = {
      let mut inner = self.inner.lock();
      let should_check_read =
        access_kind.is_read() && !inner.read.is_allow_all();
      let should_check_write =
        access_kind.is_write() && !inner.write.is_allow_all();
      if !should_check_read && !should_check_write {
        write_audit(ReadQueryDescriptor::flag_name(), &path);
        write_audit(WriteQueryDescriptor::flag_name(), &path);
        drop(inner);
        path_descriptor
      } else {
        // Use partial-deny semantics here: the operations gated by
        // `check_open` (open, stat, lstat, readDir, readFile, writeFile, …)
        // act on a single path and do not recurse, so a deny scope that lies
        // *under* the queried path should not block the operation. The strict
        // `check` (which fails on partial denies inside the requested scope)
        // remains in use for recursive operations like `fs::remove_all`
        // (`strict`).
        let path = if should_check_read {
          let inner = &mut inner.read;
          let desc = path_descriptor.into_read();
          if strict {
            inner.check(&desc, api_name)
          } else {
            inner.check_partial(&desc, api_name)
          }
          .map_err(ignored_to_not_found)?;
          desc.0
        } else {
          path_descriptor
        };
        if should_check_write {
          let inner = &mut inner.write;
          let desc = path.into_write();
          if strict {
            inner.check(&desc, api_name)?;
          } else {
            inner.check_partial(&desc, api_name)?;
          }
          desc.0
        } else {
          path
        }
      }
    };

    let special_path = match special_path {
      Some(special_path) => special_path?,
      // Don't canonicalize: lstat/readlink/readdir need to operate on the
      // un-resolved path. The /proc, /dev, /sys prefix guard inside
      // `check_special_file` still fires when the caller-supplied path is
      // itself a kernel-magic location (e.g. `/proc/self/root/...`).
      None => {
        SpecialFilePathQueryDescriptor::from_path_query_no_canonicalize(path)
      }
    };
    self.check_special_file(special_path, access_kind, api_name)
  }

  /// For a leaf access kind ([`OpenAccessKind::is_leaf`]): `path` with the
  /// folder holding its last component resolved, as
  /// `parse_special_file_descriptor` resolves a path, and that component
  /// joined as written. A path without one (`/`) is resolved whole.
  /// (Ende only.)
  fn parse_leaf_descriptor<'a>(
    &self,
    path: PathQueryDescriptor<'a>,
  ) -> Result<SpecialFilePathQueryDescriptor<'a>, PathResolveError> {
    let (Some(parent), Some(leaf)) =
      (path.path.parent(), path.path.file_name())
    else {
      return self.descriptor_parser.parse_special_file_descriptor(path);
    };
    let folder = self.descriptor_parser.parse_special_file_descriptor(
      PathQueryDescriptor {
        // The comparison form changes each component on its own, so its
        // folder is the folder's.
        cmp_path: path.cmp_path.parent().unwrap_or(parent).to_path_buf(),
        path: Cow::Owned(parent.to_path_buf()),
        requested: None,
        is_windows_device_path: path.is_windows_device_path,
        real: None,
        real_keeps_leaf: false,
      },
    )?;
    Ok(SpecialFilePathQueryDescriptor {
      requested: if folder.canonicalized {
        path
          .requested
          .or_else(|| Some(path.path.to_string_lossy().into_owned()))
      } else {
        path.requested
      },
      path: Cow::Owned(folder.path.join(leaf)),
      canonicalized: folder.canonicalized,
      fully_resolved: false,
    })
  }

  #[inline(always)]
  fn own_check_read_all(
    &self,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    self
      .inner
      .lock()
      .read
      .check_all(Some(api_name))
      .map_err(ignored_to_not_found)
  }

  #[inline(always)]
  fn own_query_read_all(&self) -> bool {
    self.inner.lock().read.query(None) == PermissionState::Granted
  }

  #[inline(always)]
  fn own_check_write_all(
    &self,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    self.inner.lock().write.check_all(Some(api_name))?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_write_partial<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.write;
    if inner.is_allow_all() {
      write_audit(WriteQueryDescriptor::flag_name(), &path);
      Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: None,
        },
        canonicalized: false,
      })
    } else {
      let desc = self.descriptor_parser.parse_path_query(path)?.into_write();
      inner.check_partial(&desc, Some(api_name))?;
      // skip checking for special permissions because we consider
      // write_partial as WriteNoFollow because it's only used for
      // fs::remove
      Ok(CheckedPath {
        path: PathWithRequested {
          path: desc.0.path,
          requested: desc.0.requested.map(Cow::Owned),
        },
        canonicalized: false,
      })
    }
  }

  /// Strict read check: every path below the query must be readable, so a
  /// denied or ignored read path inside it denies it too. For operations
  /// that carry everything inside a folder along, like a rename, where the
  /// partial check `check_open` uses would let denied files move somewhere
  /// readable. (Ende only.)
  #[inline(always)]
  fn own_check_read<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.read;
    if inner.is_allow_all() {
      write_audit(ReadQueryDescriptor::flag_name(), &path);
      Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: None,
        },
        canonicalized: false,
      })
    } else {
      let desc = self.descriptor_parser.parse_path_query(path)?.into_read();
      inner
        .check(&desc, Some(api_name))
        .map_err(ignored_to_not_found)?;
      Ok(CheckedPath {
        path: PathWithRequested {
          path: desc.0.path,
          requested: desc.0.requested.map(Cow::Owned),
        },
        canonicalized: false,
      })
    }
  }

  /// Strict counterpart of [`Self::check_write_partial`]: every path below the
  /// query must be allowed. Use this for recursive write operations such as
  /// `fs::remove_all`, where a deny scope *inside* the requested tree must still
  /// block the operation. (`check_open` deliberately uses partial semantics, so
  /// recursive callers must not route through it.)
  #[inline(always)]
  fn own_check_write<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.write;
    if inner.is_allow_all() {
      write_audit(WriteQueryDescriptor::flag_name(), &path);
      Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: None,
        },
        canonicalized: false,
      })
    } else {
      let desc = self.descriptor_parser.parse_path_query(path)?.into_write();
      inner.check(&desc, Some(api_name))?;
      // skip checking for special permissions because this is treated as
      // WriteNoFollow (it's only used for the recursive `fs::remove` path)
      Ok(CheckedPath {
        path: PathWithRequested {
          path: desc.0.path,
          requested: desc.0.requested.map(Cow::Owned),
        },
        canonicalized: false,
      })
    }
  }

  #[inline(always)]
  fn own_check_run(
    &self,
    cmd: &RunQueryDescriptor,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    self.inner.lock().run.check(cmd, Some(api_name))?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_run_all(
    &mut self,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    self.inner.lock().run.check_all(Some(api_name))?;
    Ok(())
  }

  #[inline(always)]
  fn own_query_run_all(&mut self, api_name: &str) -> bool {
    self.inner.lock().run.query_all(Some(api_name))
  }

  #[inline(always)]
  fn own_check_sys(
    &self,
    kind: &str,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    self.inner.lock().sys.check(
      &self.descriptor_parser.parse_sys_descriptor(kind)?,
      Some(api_name),
    )?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_env(&self, var: &str) -> Result<(), PermissionCheckError> {
    self.inner.lock().env.check(var, None)?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_env_all(&self) -> Result<(), PermissionCheckError> {
    self.inner.lock().env.check_all()?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_sys_all(&self) -> Result<(), PermissionCheckError> {
    self.inner.lock().sys.check_all()?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_ffi_all(&self) -> Result<(), PermissionCheckError> {
    self.inner.lock().ffi.check_all()?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_has_all_permissions(
    &self,
    context_path: &Path,
  ) -> Result<(), PermissionCheckError> {
    let inner = self.inner.lock();
    if inner.all_granted() {
      Ok(())
    } else {
      let display_name = format_display_name(context_path.to_string_lossy());
      Err(
        PermissionState::permission_denied_error(
          "all",
          Some(display_name.as_ref()),
          PermissionState::Denied,
        )
        .into(),
      )
    }
  }

  /// Checks special file access, returning the failed permission type if
  /// not successful.
  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  fn own_check_special_file<'a>(
    &self,
    path: SpecialFilePathQueryDescriptor<'a>,
    access_kind: OpenAccessKind,
    _api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    let requested = path.requested;
    let canonicalized = path.canonicalized;
    let path = path.path;

    // Safe files with no major additional side-effects.
    if cfg!(unix)
      && (path == OsStr::new("/dev/random")
        || path == OsStr::new("/dev/urandom")
        || path == OsStr::new("/dev/zero")
        || path == OsStr::new("/dev/null"))
    {
      return Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: requested.map(Cow::Owned),
        },
        canonicalized,
      });
    }

    // We allow /dev/tty access specifically for checking isatty() or reading input,
    // but we BLOCK write access to prevent permission prompt spoofing attacks.
    if cfg!(unix) && path == OsStr::new("/dev/tty") && !access_kind.is_write() {
      return Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: requested.map(Cow::Owned),
        },
        canonicalized,
      });
    }

    /// We'll allow opening /proc/self/fd/{n} without additional permissions under the following conditions:
    ///
    /// 1. n > 2. This allows for opening bash-style redirections, but not stdio
    /// 2. the fd referred to by n is a pipe
    #[cfg(unix)]
    fn is_fd_file_is_pipe(path: &Path) -> bool {
      if let Some(fd) = path.file_name()
        && let Ok(s) = std::str::from_utf8(fd.as_encoded_bytes())
        && let Ok(n) = s.parse::<i32>()
        && n > 2
      {
        // SAFETY: This is proper use of the stat syscall
        unsafe {
          let mut stat = std::mem::zeroed::<libc::stat>();
          if libc::fstat(n, &mut stat as _) == 0
            && ((stat.st_mode & libc::S_IFMT) & libc::S_IFIFO) != 0
          {
            return true;
          }
        };
      }
      false
    }

    // On unixy systems, we allow opening /dev/fd/XXX for valid FDs that
    // are pipes.
    #[cfg(unix)]
    if path.starts_with("/dev/fd") && is_fd_file_is_pipe(&path) {
      return Ok(CheckedPath {
        path: PathWithRequested {
          path,
          requested: requested.map(Cow::Owned),
        },
        canonicalized,
      });
    }

    if cfg!(target_os = "linux") {
      // On Linux, we also allow opening /proc/self/fd/XXX for valid FDs that
      // are pipes.
      #[cfg(unix)]
      if path.starts_with("/proc/self/fd") && is_fd_file_is_pipe(&path) {
        return Ok(CheckedPath {
          path: PathWithRequested {
            path,
            requested: requested.map(Cow::Owned),
          },
          canonicalized,
        });
      }
      if path.starts_with("/dev")
        || path.starts_with("/proc")
        || path.starts_with("/sys")
      {
        if path.ends_with("/environ") {
          self.check_env_all()?;
        } else if path.starts_with("/proc/pressure/") {
          // Allow /proc/pressure/* files with just --allow-read since they are
          // read-only system monitoring files that only expose performance metrics
        } else {
          self.check_has_all_permissions(&path)?;
        }
      }
    } else if cfg!(unix) {
      if path.starts_with("/dev") {
        self.check_has_all_permissions(&path)?;
      }
    } else if cfg!(target_os = "windows") {
      // \\.\nul is allowed
      let s = path.as_os_str().as_encoded_bytes();
      if s.eq_ignore_ascii_case(br#"\\.\nul"#) {
        return Ok(CheckedPath {
          path: PathWithRequested {
            path,
            requested: requested.map(Cow::Owned),
          },
          canonicalized,
        });
      }

      fn is_normalized_windows_drive_path(path: &Path) -> bool {
        let s = path.as_os_str().as_encoded_bytes();
        if s.starts_with(br#"\\"#) {
          // \\?\X:\
          if s.starts_with(br#"\\?\"#) && s.len() >= 7 {
            s[4].is_ascii_alphabetic() && s[5] == b':' && s[6] == b'\\'
          } else {
            false
          }
        } else {
          // the input path was normalized with strip_unc_prefix, so it's a
          // normalized windows drive path
          true
        }
      }

      // If this is a normalized drive path, accept it
      if !is_normalized_windows_drive_path(&path) {
        self.check_has_all_permissions(&path)?;
      }
    } else {
      unimplemented!()
    }
    Ok(CheckedPath {
      path: PathWithRequested {
        path,
        requested: requested.map(Cow::Owned),
      },
      canonicalized,
    })
  }

  #[inline(always)]
  fn own_check_net_url(
    &mut self,
    url: &Url,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    audit_and_skip_check_if_is_permission_fully_granted!(
      inner.net,
      NetDescriptor::flag_name(),
      url
    );
    let desc = self.descriptor_parser.parse_net_descriptor_from_url(url)?;
    inner.net.check(&desc, Some(api_name))?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_net<T: AsRef<str>>(
    &mut self,
    host: &(T, Option<u16>),
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.net;
    audit_and_skip_check_if_is_permission_fully_granted!(
      inner,
      NetDescriptor::flag_name(),
      {
        let hostname = Host::parse_for_query(host.0.as_ref())?;
        let descriptor = NetDescriptor(hostname, host.1.map(Into::into));
        descriptor.display_name().into_owned()
      }
    );
    let hostname = Host::parse_for_query(host.0.as_ref())?;
    let descriptor = NetDescriptor(hostname, host.1.map(Into::into));
    inner.check(&descriptor, Some(api_name))?;
    Ok(())
  }

  /// After resolving a hostname to an IP address, check that the resolved
  /// IP is not in the deny list. This prevents bypassing IP-literal deny
  /// rules via numeric hostname aliases or attacker-controlled DNS.
  #[inline(always)]
  fn own_check_net_resolved(
    &mut self,
    resolved_ip: &std::net::IpAddr,
    port: u16,
    // the denial names the resolved address rather than the API that reached
    // it, so the API name is only here to keep call sites uniform
    _api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    let desc =
      NetDescriptor(Host::Ip(normalize_ip(*resolved_ip)), Some(port.into()));
    inner.net.check_resolved_ip_deny(&desc)?;
    Ok(())
  }

  /// After resolving a module specifier's hostname to an IP address, check
  /// that the resolved IP is not in the import deny list. This prevents
  /// bypassing IP-literal `--deny-import` rules via hostname aliases that
  /// resolve to the denied IP.
  #[inline(always)]
  fn own_check_import_resolved(
    &mut self,
    resolved_ip: &std::net::IpAddr,
    port: u16,
    _api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    let desc = ImportDescriptor(NetDescriptor(
      Host::Ip(*resolved_ip),
      Some(port.into()),
    ));
    inner.import.check_resolved_ip_deny(&desc)?;
    Ok(())
  }

  /// Checks the addresses a URL's hostname resolves to against the import
  /// deny list.
  ///
  /// The deny check that runs on the specifier sees only the hostname the
  /// user wrote, which says nothing about where that name points: a wildcard
  /// DNS alias like `127.0.0.1.nip.io`, or any record aimed at a denied
  /// address, passes it. The connector re-checks each address it is about to
  /// connect to, but a module served from the HTTP cache opens no connection
  /// at all, so the check has to happen here as well to decide whether the
  /// module may be loaded rather than merely whether it may be fetched.
  fn check_import_resolved_host(
    &self,
    url: &Url,
  ) -> Result<(), PermissionCheckError> {
    if !self.inner.lock().import.has_ip_deny_rules() {
      return Ok(());
    }
    // an IP literal was already compared against the deny rules directly
    let Some(url::Host::Domain(host)) = url.host() else {
      return Ok(());
    };
    let Some(port) = url.port_or_known_default() else {
      return Ok(());
    };
    // Resolve before taking the lock: `resolve_host` may block on DNS and must
    // not hold the permissions lock while it does.
    let ips = self.resolve_host(host, port);
    if ips.is_empty() {
      return Ok(());
    }
    let inner = self.inner.lock();
    for ip in ips {
      let desc =
        ImportDescriptor(NetDescriptor(Host::Ip(ip), Some(port.into())));
      check_deny_only(&inner.import, &desc)?;
    }
    Ok(())
  }

  /// Resolves a host for the deny check, memoized for the life of the
  /// container.
  ///
  /// This is a blocking `getaddrinfo` on the caller's thread — deliberately, on
  /// a path already gated by `has_ip_deny_rules` (so it never runs unless an
  /// IP-literal `--deny-import` rule exists) and only reached from the
  /// synchronous [`Self::check_specifier`]. The lookup it duplicates for a live
  /// fetch is redone by the connector anyway; its unique job is the cached
  /// path, where no connection is opened and thus no other lookup happens.
  ///
  /// A failed lookup yields no addresses rather than an error: nothing is
  /// denied by a name that resolves to nothing, and the fetch this check
  /// precedes will report the resolution failure with far better context.
  /// Results are memoized because a graph commonly pulls dozens of modules
  /// from one host, and because the connector — which runs its own lookup at
  /// connect time — is what ultimately decides where a connection goes.
  fn resolve_host(&self, host: &str, port: u16) -> Vec<std::net::IpAddr> {
    let key = (host.to_string(), port);
    if let Some(ips) = self.resolved_import_hosts.lock().get(&key) {
      return ips.clone();
    }
    let lookup_host = if is_localhost_subdomain(host) {
      "localhost"
    } else {
      host
    };
    let ips = std::net::ToSocketAddrs::to_socket_addrs(&(lookup_host, port))
      .map(|addrs| addrs.map(|addr| addr.ip()).collect::<Vec<_>>())
      .unwrap_or_default();
    self.resolved_import_hosts.lock().insert(key, ips.clone());
    ips
  }

  #[inline(always)]
  fn own_check_net_vsock(
    &mut self,
    cid: u32,
    port: u32,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    audit_and_skip_check_if_is_permission_fully_granted!(
      inner.net,
      NetDescriptor::flag_name(),
      format!("{cid}:{port}")
    );
    let desc = NetDescriptor(Host::Vsock(cid), Some(port));
    inner.net.check(&desc, Some(api_name))?;
    Ok(())
  }

  /// Network permission check for Unix domain socket endpoints.
  ///
  /// `path` must already be resolved to an absolute path (typically by the
  /// caller's earlier `check_open` pass). Matched lexically against
  /// `--allow-net=unix:<absolute-path>` rules. Both sides are lexically
  /// normalized (`.`/`..` components removed; rules at parse time, the query
  /// path by `check_open`), but symlinks are deliberately not resolved,
  /// mirroring `check_open`'s symlink-location semantics: a rule scopes the
  /// socket *location*, not the inode it points at.
  ///
  /// Abstract socket paths (Linux, leading NUL) are not absolute, so they
  /// cannot be expressed as a scoped `unix:` rule and are only reachable via
  /// an unscoped `--allow-net` grant.
  fn own_check_net_unix_socket(
    &mut self,
    path: &Path,
    api_name: Option<&str>,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    audit_and_skip_check_if_is_permission_fully_granted!(
      inner.net,
      NetDescriptor::flag_name(),
      format!("unix:{}", path.display())
    );
    let desc = NetDescriptor(Host::UnixSocket(path.to_path_buf()), None);
    inner.net.check(&desc, api_name)?;
    Ok(())
  }

  #[inline(always)]
  fn own_check_ffi<'a>(
    &mut self,
    path: Cow<'a, Path>,
  ) -> Result<Cow<'a, Path>, PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.ffi;
    if inner.is_allow_all() {
      write_audit(FfiQueryDescriptor::flag_name(), &path);
      Ok(path)
    } else {
      let desc = self.descriptor_parser.parse_path_query(path)?.into_ffi();
      inner.check(&desc, None)?;
      Ok(desc.0.path)
    }
  }

  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  #[inline(always)]
  fn own_check_ffi_partial_no_path(
    &mut self,
  ) -> Result<(), PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.ffi;
    if !inner.is_allow_all() {
      inner.check_partial(None)?;
    } else {
      write_audit(FfiQueryDescriptor::flag_name(), ());
    }
    Ok(())
  }

  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  #[inline(always)]
  fn own_check_ffi_partial_with_path<'a>(
    &mut self,
    path: Cow<'a, Path>,
  ) -> Result<Cow<'a, Path>, PermissionCheckError> {
    let mut inner = self.inner.lock();
    let inner = &mut inner.ffi;
    if inner.is_allow_all() {
      write_audit(FfiQueryDescriptor::flag_name(), &path);
      Ok(path)
    } else {
      let desc = self.descriptor_parser.parse_path_query(path)?.into_ffi();
      inner.check_partial(Some(&desc))?;
      Ok(desc.0.path)
    }
  }

  // query

  #[inline(always)]
  fn own_query_read(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let inner = self.inner.lock();
    let permission = &inner.read;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_read(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_query_write(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let inner = self.inner.lock();
    let permission = &inner.write;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_write(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_query_net(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    let inner = self.inner.lock();
    let permission = &inner.net;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        match host {
          None => None,
          Some(h) => Some(self.descriptor_parser.parse_net_query(h)?),
        }
        .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_query_env(&self, var: Option<&str>) -> PermissionState {
    let inner = self.inner.lock();
    let permission = &inner.env;
    if permission.is_allow_all() {
      return PermissionState::Granted;
    }
    permission.query(var)
  }

  #[inline(always)]
  fn own_query_sys(
    &self,
    kind: Option<&str>,
  ) -> Result<PermissionState, SysDescriptorParseError> {
    let inner = self.inner.lock();
    let permission = &inner.sys;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        kind
          .map(|kind| self.descriptor_parser.parse_sys_descriptor(kind))
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_query_run(
    &self,
    cmd: Option<&str>,
  ) -> Result<PermissionState, RunDescriptorParseError> {
    let inner = self.inner.lock();
    let permission = &inner.run;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        cmd
          .map(|request| self.descriptor_parser.parse_run_query(request))
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_query_ffi(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let inner = self.inner.lock();
    let permission = &inner.ffi;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_ffi(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_query_import(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    let inner = self.inner.lock();
    let permission = &inner.import;
    if permission.is_allow_all() {
      return Ok(PermissionState::Granted);
    }
    Ok(
      permission.query(
        match host {
          None => None,
          Some(h) => {
            Some(self.descriptor_parser.parse_net_query(h)?.into_import())
          }
        }
        .as_ref(),
      ),
    )
  }

  // revoke

  #[inline(always)]
  pub fn revoke_read(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    Ok(
      self.inner.lock().read.revoke(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_read(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  pub fn revoke_write(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    Ok(
      self.inner.lock().write.revoke(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_write(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  pub fn revoke_net(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    Ok(
      self.inner.lock().net.revoke(
        match host {
          None => None,
          Some(h) => Some(self.descriptor_parser.parse_net_query(h)?),
        }
        .as_ref(),
      ),
    )
  }

  #[inline(always)]
  pub fn revoke_env(&self, var: Option<&str>) -> PermissionState {
    self.inner.lock().env.revoke(var)
  }

  #[inline(always)]
  pub fn revoke_sys(
    &self,
    kind: Option<&str>,
  ) -> Result<PermissionState, SysDescriptorParseError> {
    Ok(
      self.inner.lock().sys.revoke(
        kind
          .map(|kind| self.descriptor_parser.parse_sys_descriptor(kind))
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  pub fn revoke_run(
    &self,
    cmd: Option<&str>,
  ) -> Result<PermissionState, RunDescriptorParseError> {
    Ok(
      self.inner.lock().run.revoke(
        cmd
          .map(|request| self.descriptor_parser.parse_run_query(request))
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  pub fn revoke_ffi(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    Ok(
      self.inner.lock().ffi.revoke(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_ffi(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  pub fn revoke_import(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    Ok(
      self.inner.lock().import.revoke(
        match host {
          None => None,
          Some(h) => {
            Some(self.descriptor_parser.parse_net_query(h)?.into_import())
          }
        }
        .as_ref(),
      ),
    )
  }

  // request

  #[inline(always)]
  fn own_request_read(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    Ok(
      self.inner.lock().read.request(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_read(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_request_write(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    Ok(
      self.inner.lock().write.request(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_write(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_request_net(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    Ok(
      self.inner.lock().net.request(
        match host {
          None => None,
          Some(h) => Some(self.descriptor_parser.parse_net_query(h)?),
        }
        .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_request_env(&self, var: Option<&str>) -> PermissionState {
    self.inner.lock().env.request(var)
  }

  #[inline(always)]
  fn own_request_sys(
    &self,
    kind: Option<&str>,
  ) -> Result<PermissionState, SysDescriptorParseError> {
    Ok(
      self.inner.lock().sys.request(
        kind
          .map(|kind| self.descriptor_parser.parse_sys_descriptor(kind))
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_request_run(
    &self,
    cmd: Option<&str>,
  ) -> Result<PermissionState, RunDescriptorParseError> {
    Ok(
      self.inner.lock().run.request(
        cmd
          .map(|request| self.descriptor_parser.parse_run_query(request))
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_request_ffi(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    Ok(
      self.inner.lock().ffi.request(
        path
          .map(|path| {
            Ok::<_, PathResolveError>(
              self
                .descriptor_parser
                .parse_path_query(Cow::Borrowed(Path::new(path)))?
                .into_ffi(),
            )
          })
          .transpose()?
          .as_ref(),
      ),
    )
  }

  #[inline(always)]
  fn own_request_import(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    Ok(
      self.inner.lock().import.request(
        match host {
          None => None,
          Some(h) => {
            Some(self.descriptor_parser.parse_net_query(h)?.into_import())
          }
        }
        .as_ref(),
      ),
    )
  }
}

/// The checks ops call. Each checks this container (`own_*`) and then, for a
/// sandbox, the app's (see [`PermissionsContainer::chained_to`]). Revoking
/// only ever narrows this container.
impl PermissionsContainer {
  #[inline(always)]
  pub fn check_specifier(
    &self,
    specifier: &Url,
    kind: CheckSpecifierKind,
  ) -> Result<(), PermissionCheckError> {
    self.check_specifier_resolved(specifier, kind, None)
  }

  /// As [`Self::check_specifier`]; `resolved` as for
  /// `own_check_specifier`.
  fn check_specifier_resolved(
    &self,
    specifier: &Url,
    kind: CheckSpecifierKind,
    resolved: Option<ResolvedImport<'_>>,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_specifier(specifier, kind, resolved);
    self.explained(own, |c| {
      c.own_check_specifier(specifier, kind, resolved).is_ok()
    })?;
    self
      .check_app(|app| app.check_specifier_resolved(specifier, kind, resolved))
  }

  /// (Ende only.) As [`Self::check_specifier`] for a local file about to
  /// be read, resolving its path once: rules match where the file really
  /// is, and that path is returned for the read to open without following
  /// symlinks (`ende_fs::verified`), so the read reaches the file the check
  /// approved. `moved_to`: where an open of the path returned earlier
  /// landed instead (the path changed since), to check before a second
  /// attempt there. A denial names the path as imported.
  ///
  /// As `Ende.readFile` checks a path ([`Self::check_open`]): the
  /// special-file guard applies to the path resolved (a link into `/dev`,
  /// or on Linux `/proc` and `/sys`, needs more than read access), and
  /// under `-A` (every permission granted, here and up the sandbox chain)
  /// nothing is resolved or verified. A path that can't be resolved (a
  /// folder on it is a file, a link loop, a folder that can't be searched)
  /// is returned as written, to be read only if no symlink is on it; a
  /// Linux `/proc` or `/dev` path isn't resolved and is read as written.
  pub fn check_file_import(
    &self,
    specifier: &Url,
    kind: CheckSpecifierKind,
    moved_to: Option<PathBuf>,
  ) -> Result<CheckedPathBuf, PermissionCheckError> {
    let path = url_to_file_path(specifier)
      .map_err(|_| PermissionCheckError::InvalidFilePath(specifier.clone()))?;
    if moved_to.is_none() && self.all_granted_up_the_chain() {
      self.check_specifier(specifier, kind)?;
      return Ok(CheckedPathBuf::unsafe_new(path));
    }
    let as_imported =
      PathQueryDescriptor::new_known_absolute(Cow::Borrowed(&path));
    // (path, whether it was resolved, whether it is to be verified,
    // whether it is a path the parser leaves as written on purpose: a
    // Windows device path, a Linux `/proc` or `/dev` path, whether the
    // whole path resolved: the file was there)
    let (real, resolved, verified, special, whole) = match moved_to {
      Some(real) => (real, true, true, false, true),
      None => match self
        .descriptor_parser
        .parse_special_file_descriptor(as_imported.clone())
      {
        Ok(special) => {
          let resolved = special.canonicalized;
          let whole = special.fully_resolved;
          (
            special.path.into_owned(),
            resolved,
            resolved,
            !resolved,
            whole,
          )
        }
        Err(_) => (as_imported.path.to_path_buf(), false, true, false, false),
      },
    };
    if resolved {
      self.check_specifier_resolved(
        specifier,
        kind,
        Some(ResolvedImport {
          as_imported: &as_imported,
          real: &real,
        }),
      )?;
    } else {
      self.check_specifier(specifier, kind)?;
    }
    // On Windows the guard refuses every path not on a drive letter, so
    // it runs only for a device path there: a project on a network share
    // or a mapped drive (resolved to `\\server\share\...`) or under a volume
    // mount point imports its own files as it did before the guard.
    if !cfg!(windows) || special {
      self.check_special_file(
        SpecialFilePathQueryDescriptor {
          path: Cow::Borrowed(&real),
          requested: Some(path.to_string_lossy().into_owned()),
          canonicalized: resolved,
          fully_resolved: whole,
        },
        OpenAccessKind::Read,
        Some("import()"),
      )?;
    }
    Ok(CheckedPathBuf {
      path: PathBufWithRequested {
        requested: Some(path.to_string_lossy().into_owned()),
        path: real,
      },
      canonicalized: verified,
      resolved: whole,
    })
  }

  /// (Ende only.) For a read the program didn't ask for (the error
  /// printer's: an external source map, or a line of a file a map names):
  /// `specifier`'s path resolved once, as [`Self::check_file_import`]
  /// resolves it, and the read state a dynamic import of it would have
  /// there (`moved_to`: where an open of the path returned earlier landed
  /// instead): grants match the path as imported, rules that ask where it
  /// really is match that. Queries only: nothing prompts, no permission
  /// broker is asked and nothing is audited. `None` for a path the
  /// special-file guard looks at (`/dev`, on Linux `/proc` and `/sys`, a
  /// Windows device path), which isn't read so. Under `-A`, the path as
  /// written, granted.
  pub fn query_file_import(
    &self,
    specifier: &Url,
    moved_to: Option<PathBuf>,
  ) -> Option<(CheckedPathBuf, PermissionState)> {
    let path = url_to_file_path(specifier).ok()?;
    if moved_to.is_none() && self.all_granted_up_the_chain() {
      return Some((
        CheckedPathBuf::unsafe_new(path),
        PermissionState::Granted,
      ));
    }
    let as_imported =
      PathQueryDescriptor::new_known_absolute(Cow::Borrowed(&path));
    // (path, whether it was resolved, whether the parser left it as
    // written on purpose, whether the whole path resolved)
    let (real, resolved, special, whole) = match moved_to {
      Some(real) => (real, true, false, true),
      None => match self
        .descriptor_parser
        .parse_special_file_descriptor(as_imported.clone())
      {
        Ok(special) => {
          let resolved = special.canonicalized;
          let whole = special.fully_resolved;
          (special.path.into_owned(), resolved, !resolved, whole)
        }
        Err(_) => (path.clone(), false, false, false),
      },
    };
    if special
      || (cfg!(unix) && real.starts_with("/dev"))
      || (cfg!(target_os = "linux")
        && (real.starts_with("/proc") || real.starts_with("/sys")))
    {
      return None;
    }
    let state = if resolved {
      self.query_resolved_read(&ResolvedImport {
        as_imported: &as_imported,
        real: &real,
      })
    } else {
      self.query_read(Some(path.to_str()?)).ok()?
    };
    Some((
      CheckedPathBuf {
        path: PathBufWithRequested {
          requested: Some(path.to_string_lossy().into_owned()),
          path: real,
        },
        canonicalized: true,
        resolved: whole,
      },
      state,
    ))
  }

  /// The read state of a dynamic import of `resolved`, as
  /// `check_specifier_resolved` decides it, by queries, here and in the
  /// app this container is chained to.
  fn query_resolved_read(
    &self,
    resolved: &ResolvedImport<'_>,
  ) -> PermissionState {
    let own = {
      let inner = self.inner.lock();
      if inner.read.is_allow_all() {
        PermissionState::Granted
      } else if self
        .file_imports
        .as_deref()
        .is_some_and(|imports| imports.resolve_symlinks)
      {
        // As `own_check_specifier`: the file the import will read.
        inner.read.query(Some(
          &PathQueryDescriptor::new_known_absolute(Cow::Borrowed(
            resolved.real,
          ))
          .into_read(),
        ))
      } else {
        inner
          .read
          .query(Some(&resolved.descriptor(&inner.read).into_read()))
      }
    };
    self
      .query_app::<std::convert::Infallible>(own, |app| {
        Ok(app.query_resolved_read(resolved))
      })
      .unwrap_or(own)
  }

  /// Whether every permission is granted here and up the sandbox chain
  /// (`-A`), as `check_open` skips resolving a path.
  fn all_granted_up_the_chain(&self) -> bool {
    self.inner.lock().all_granted()
      && self
        .app
        .as_ref()
        .is_none_or(|app| app.current().all_granted_up_the_chain())
  }

  /// Whether reads are allowed everywhere here and up the sandbox chain,
  /// with no rule narrowing them: no read check depends on where a path
  /// leads, and no import is refused for coming from outside the project
  /// folder (see [`Self::check_import_outside_project`]).
  pub fn reads_unrestricted(&self) -> bool {
    self.inner.lock().read.is_allow_all()
      && self
        .app
        .as_ref()
        .is_none_or(|app| app.current().reads_unrestricted())
  }

  /// (Ende only.) Checks an import of a local file from outside the project
  /// folder: as a dynamic import, needing read access. A rule naming the
  /// path refuses it in its own words; a missing grant (or a refused
  /// prompt) in `message`'s, unless the denial is already worded (an
  /// extension's scope).
  pub fn check_import_outside_project(
    &self,
    specifier: &Url,
    message: impl FnOnce() -> String,
  ) -> Result<(), PermissionCheckError> {
    self.check_specifier(specifier, CheckSpecifierKind::Static)?;
    self
      .check_specifier(specifier, CheckSpecifierKind::Dynamic)
      .map_err(|err| match err {
        PermissionCheckError::PermissionDenied(mut denied)
          if denied.custom_message.is_none() =>
        {
          denied.custom_message = Some(message());
          PermissionCheckError::PermissionDenied(denied)
        }
        err => err,
      })
  }

  #[inline(always)]
  fn check_open_with_requested<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    blind_requested: Option<&str>,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self.check_open_resolved(
      path,
      access_kind,
      blind_requested,
      api_name,
      None,
      false,
    )
  }

  /// (Ende only.) As [`Self::check_open`], but strict, as
  /// [`Self::check_write`] and [`Self::check_read`] are: a denied path
  /// inside `path` denies it too. For an operation that carries everything
  /// inside a folder along (a recursive remove, a rename), matched against
  /// the path the operation gets.
  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  pub fn check_open_strict<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self.check_open_resolved(path, access_kind, None, api_name, None, true)
  }

  /// (Ende only.) As [`Self::check_open_strict`], naming the path in a
  /// denial as `display` does, as [`Self::check_open_blind`] does.
  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  pub fn check_open_strict_blind<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    display: &str,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    self.check_open_resolved(
      path,
      access_kind,
      Some(display),
      api_name,
      None,
      true,
    )
  }

  /// As `check_open_with_requested`; `resolved` is where a sandbox's own
  /// check resolved the path, so the app's rules match the path the
  /// operation gets rather than resolving it again. `strict`: see
  /// [`Self::check_open_strict`].
  fn check_open_resolved<'a>(
    &self,
    path: Cow<'a, Path>,
    access_kind: OpenAccessKind,
    blind_requested: Option<&str>,
    api_name: Option<&str>,
    resolved: Option<&Path>,
    strict: bool,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if access_kind.is_write()
      && let Some(err) = labelled_write_denial(&path, None)
    {
      return Err(err);
    }
    // (Ende only.) Kept to check the labelled-write guard again where the
    // check below resolves the path.
    let labelled_write = (access_kind.is_write()
      && THREAD_LABEL.with(|cell| cell.borrow().is_some()))
    .then(|| path.clone());
    if self.app.is_none() {
      let checked = self.own_check_open_with_requested(
        path,
        access_kind,
        blind_requested,
        api_name,
        resolved,
        strict,
      )?;
      return labelled_write_recheck(labelled_write.as_deref(), checked);
    }
    let own = self.own_check_open_with_requested(
      path.clone(),
      access_kind,
      blind_requested,
      api_name,
      resolved,
      strict,
    );
    let checked = self.explained(own, |c| {
      c.own_check_open_with_requested(
        path.clone(),
        access_kind,
        blind_requested,
        api_name,
        resolved,
        strict,
      )
      .is_ok()
    })?;
    let resolved = checked
      .canonicalized
      .then(|| checked.path.path.to_path_buf());
    let mut by_app = None;
    self.check_app(|app| {
      by_app = Some(app.check_open_resolved(
        path,
        access_kind,
        blind_requested,
        api_name,
        resolved.as_deref(),
        strict,
      )?);
      Ok(())
    })?;
    // A sandbox granted everything doesn't resolve the path; then the
    // operation gets the path the app's rules were matched against.
    let checked = match by_app {
      Some(by_app) if !checked.canonicalized && by_app.canonicalized => by_app,
      _ => checked,
    };
    labelled_write_recheck(labelled_write.as_deref(), checked)
  }

  #[inline(always)]
  pub fn check_read_all(
    &self,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_read_all(api_name);
    self.explained(own, |c| c.own_check_read_all(api_name).is_ok())?;
    self.check_app(|app| app.check_read_all(api_name))
  }

  #[inline(always)]
  pub fn query_read_all(&self) -> bool {
    self.own_query_read_all()
      && self
        .app
        .as_ref()
        .is_none_or(|app| app.current().query_read_all())
  }

  #[inline(always)]
  pub fn check_write_all(
    &self,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_write_all(api_name);
    self.explained(own, |c| c.own_check_write_all(api_name).is_ok())?;
    self.check_app(|app| app.check_write_all(api_name))
  }

  /// Strict read check (see `own_check_read`): a denied or ignored read
  /// path inside `path` denies it too. (Ende only.)
  #[inline(always)]
  pub fn check_read<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if self.app.is_none() {
      return self.own_check_read(path, api_name);
    }
    let own = self.own_check_read(path.clone(), api_name);
    let checked = self
      .explained(own, |c| c.own_check_read(path.clone(), api_name).is_ok())?;
    self.check_app(|app| app.check_read(path, api_name))?;
    Ok(checked)
  }

  #[inline(always)]
  pub fn check_write_partial<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if let Some(err) = labelled_write_denial(&path, None) {
      return Err(err);
    }
    if self.app.is_none() {
      return self.own_check_write_partial(path, api_name);
    }
    let own = self.own_check_write_partial(path.clone(), api_name);
    let checked = self.explained(own, |c| {
      c.own_check_write_partial(path.clone(), api_name).is_ok()
    })?;
    self.check_app(|app| app.check_write_partial(path, api_name))?;
    Ok(checked)
  }

  #[inline(always)]
  pub fn check_write<'a>(
    &self,
    path: Cow<'a, Path>,
    api_name: &str,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if let Some(err) = labelled_write_denial(&path, None) {
      return Err(err);
    }
    if self.app.is_none() {
      return self.own_check_write(path, api_name);
    }
    let own = self.own_check_write(path.clone(), api_name);
    let checked = self
      .explained(own, |c| c.own_check_write(path.clone(), api_name).is_ok())?;
    self.check_app(|app| app.check_write(path, api_name))?;
    Ok(checked)
  }

  #[inline(always)]
  pub fn check_run(
    &self,
    cmd: &RunQueryDescriptor,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_run(cmd, api_name);
    self.explained(own, |c| c.own_check_run(cmd, api_name).is_ok())?;
    self.check_app(|app| app.check_run(cmd, api_name))
  }

  #[inline(always)]
  pub fn check_run_all(
    &mut self,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_run_all(api_name);
    self.explained(own, |c| c.own_check_run_all(api_name).is_ok())?;
    self.check_app(|app| app.check_run_all(api_name))
  }

  #[inline(always)]
  pub fn query_run_all(&mut self, api_name: &str) -> bool {
    self.own_query_run_all(api_name)
      && self
        .app
        .as_ref()
        .is_none_or(|app| app.current().query_run_all(api_name))
  }

  #[inline(always)]
  pub fn check_sys(
    &self,
    kind: &str,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_sys(kind, api_name);
    self.explained(own, |c| c.own_check_sys(kind, api_name).is_ok())?;
    self.check_app(|app| app.check_sys(kind, api_name))
  }

  #[inline(always)]
  pub fn check_env(&self, var: &str) -> Result<(), PermissionCheckError> {
    let own = self.own_check_env(var);
    self.explained(own, |c| c.own_check_env(var).is_ok())?;
    self.check_app(|app| app.check_env(var))
  }

  #[inline(always)]
  pub fn check_env_all(&self) -> Result<(), PermissionCheckError> {
    let own = self.own_check_env_all();
    self.explained(own, |c| c.own_check_env_all().is_ok())?;
    self.check_app(|app| app.check_env_all())
  }

  #[inline(always)]
  pub fn check_sys_all(&self) -> Result<(), PermissionCheckError> {
    let own = self.own_check_sys_all();
    self.explained(own, |c| c.own_check_sys_all().is_ok())?;
    self.check_app(|app| app.check_sys_all())
  }

  #[inline(always)]
  pub fn check_ffi_all(&self) -> Result<(), PermissionCheckError> {
    let own = self.own_check_ffi_all();
    self.explained(own, |c| c.own_check_ffi_all().is_ok())?;
    self.check_app(|app| app.check_ffi_all())
  }

  #[inline(always)]
  pub fn check_has_all_permissions(
    &self,
    context_path: &Path,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_has_all_permissions(context_path);
    self.explained(own, |c| {
      c.own_check_has_all_permissions(context_path).is_ok()
    })?;
    self.check_app(|app| app.check_has_all_permissions(context_path))
  }

  /// Checks special file access, returning the failed permission type if
  /// not successful.
  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  pub fn check_special_file<'a>(
    &self,
    path: SpecialFilePathQueryDescriptor<'a>,
    access_kind: OpenAccessKind,
    api_name: Option<&str>,
  ) -> Result<CheckedPath<'a>, PermissionCheckError> {
    if self.app.is_none() {
      return self.own_check_special_file(path, access_kind, api_name);
    }
    let for_app = SpecialFilePathQueryDescriptor {
      path: path.path.clone(),
      requested: path.requested.clone(),
      canonicalized: path.canonicalized,
      fully_resolved: path.fully_resolved,
    };
    let checked = self.own_check_special_file(path, access_kind, api_name)?;
    self.check_app(|app| {
      app.check_special_file(for_app, access_kind, api_name)
    })?;
    Ok(checked)
  }

  #[inline(always)]
  pub fn check_net_url(
    &mut self,
    url: &Url,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_net_url(url, api_name);
    self.explained(own, |c| c.own_check_net_url(url, api_name).is_ok())?;
    self.check_app(|app| app.check_net_url(url, api_name))
  }

  #[inline(always)]
  pub fn check_net<T: AsRef<str>>(
    &mut self,
    host: &(T, Option<u16>),
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_net(host, api_name);
    self.explained(own, |c| c.own_check_net(host, api_name).is_ok())?;
    self.check_app(|app| app.check_net(host, api_name))
  }

  /// After resolving a hostname to an IP address, check that the resolved
  /// IP is not in the deny list. This prevents bypassing IP-literal deny
  /// rules via numeric hostname aliases or attacker-controlled DNS.
  #[inline(always)]
  pub fn check_net_resolved(
    &mut self,
    resolved_ip: &std::net::IpAddr,
    port: u16,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_net_resolved(resolved_ip, port, api_name);
    self.explained(own, |c| {
      c.own_check_net_resolved(resolved_ip, port, api_name)
        .is_ok()
    })?;
    self.check_app(|app| app.check_net_resolved(resolved_ip, port, api_name))
  }

  /// After resolving a module specifier's hostname to an IP address, check
  /// that the resolved IP is not in the import deny list.
  #[inline(always)]
  pub fn check_import_resolved(
    &mut self,
    resolved_ip: &std::net::IpAddr,
    port: u16,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_import_resolved(resolved_ip, port, api_name);
    self.explained(own, |c| {
      c.own_check_import_resolved(resolved_ip, port, api_name)
        .is_ok()
    })?;
    self.check_app(|app| app.check_import_resolved(resolved_ip, port, api_name))
  }

  #[inline(always)]
  pub fn check_net_vsock(
    &mut self,
    cid: u32,
    port: u32,
    api_name: &str,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_net_vsock(cid, port, api_name);
    self
      .explained(own, |c| c.own_check_net_vsock(cid, port, api_name).is_ok())?;
    self.check_app(|app| app.check_net_vsock(cid, port, api_name))
  }

  /// Network permission check for Unix domain socket endpoints (see
  /// `own_check_net_unix_socket`).
  pub fn check_net_unix_socket(
    &mut self,
    path: &Path,
    api_name: Option<&str>,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_net_unix_socket(path, api_name);
    self.explained(own, |c| {
      c.own_check_net_unix_socket(path, api_name).is_ok()
    })?;
    self.check_app(|app| app.check_net_unix_socket(path, api_name))
  }

  #[inline(always)]
  pub fn check_ffi<'a>(
    &mut self,
    path: Cow<'a, Path>,
  ) -> Result<Cow<'a, Path>, PermissionCheckError> {
    if self.app.is_none() {
      return self.own_check_ffi(path);
    }
    let own = self.own_check_ffi(path.clone());
    let checked =
      self.explained(own, |c| c.own_check_ffi(path.clone()).is_ok())?;
    self.check_app(|app| app.check_ffi(path))?;
    Ok(checked)
  }

  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  #[inline(always)]
  pub fn check_ffi_partial_no_path(
    &mut self,
  ) -> Result<(), PermissionCheckError> {
    let own = self.own_check_ffi_partial_no_path();
    self.explained(own, |c| c.own_check_ffi_partial_no_path().is_ok())?;
    self.check_app(|app| app.check_ffi_partial_no_path())
  }

  #[must_use = "the resolved return value to mitigate time-of-check to time-of-use issues"]
  #[inline(always)]
  pub fn check_ffi_partial_with_path<'a>(
    &mut self,
    path: Cow<'a, Path>,
  ) -> Result<Cow<'a, Path>, PermissionCheckError> {
    if self.app.is_none() {
      return self.own_check_ffi_partial_with_path(path);
    }
    let own = self.own_check_ffi_partial_with_path(path.clone());
    let checked = self.explained(own, |c| {
      c.own_check_ffi_partial_with_path(path.clone()).is_ok()
    })?;
    self.check_app(|app| app.check_ffi_partial_with_path(path))?;
    Ok(checked)
  }

  // query

  #[inline(always)]
  pub fn query_read(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let own = self.own_query_read(path)?;
    self.query_app(own, |app| app.query_read(path))
  }

  /// (Ende only.) Whether read access may be narrower than it was when a
  /// path was checked: a `--deny-read` or `--ignore-read` rule or a refused
  /// prompt is set, or a grant was revoked, here or in the app this
  /// container is chained to. While it isn't, a path inside a folder whose
  /// read access was checked is readable without asking [`Self::may_read`].
  pub fn read_may_be_narrowed(&self) -> bool {
    self.inner.lock().read.may_narrow()
      || self
        .app
        .as_ref()
        .is_some_and(|app| app.current().read_may_be_narrowed())
  }

  /// (Ende only.) Whether a read query for `path` is granted, wholly or but
  /// for a deny rule inside it, here and in the app this container is
  /// chained to. Never prompts: a path that would prompt isn't readable. As
  /// [`Self::query_read`], but for any path, not only UTF-8 ones.
  pub fn may_read(&self, path: &Path) -> bool {
    self.own_may_read(path)
      && self
        .app
        .as_ref()
        .is_none_or(|app| app.current().may_read(path))
  }

  fn own_may_read(&self, path: &Path) -> bool {
    let inner = self.inner.lock();
    if inner.read.is_allow_all() {
      return true;
    }
    let Ok(desc) = self.descriptor_parser.parse_path_query(Cow::Borrowed(path))
    else {
      return false;
    };
    matches!(
      inner.read.query(Some(&desc.into_read())),
      PermissionState::Granted | PermissionState::GrantedPartial
    )
  }

  #[inline(always)]
  pub fn query_write(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let own = self.own_query_write(path)?;
    self.query_app(own, |app| app.query_write(path))
  }

  #[inline(always)]
  pub fn query_net(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    let own = self.own_query_net(host)?;
    self.query_app(own, |app| app.query_net(host))
  }

  #[inline(always)]
  pub fn query_env(&self, var: Option<&str>) -> PermissionState {
    let own = self.own_query_env(var);
    match self
      .query_app::<std::convert::Infallible>(own, |app| Ok(app.query_env(var)))
    {
      Ok(state) => state,
    }
  }

  #[inline(always)]
  pub fn query_sys(
    &self,
    kind: Option<&str>,
  ) -> Result<PermissionState, SysDescriptorParseError> {
    let own = self.own_query_sys(kind)?;
    self.query_app(own, |app| app.query_sys(kind))
  }

  #[inline(always)]
  pub fn query_run(
    &self,
    cmd: Option<&str>,
  ) -> Result<PermissionState, RunDescriptorParseError> {
    let own = self.own_query_run(cmd)?;
    self.query_app(own, |app| app.query_run(cmd))
  }

  #[inline(always)]
  pub fn query_ffi(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let own = self.own_query_ffi(path)?;
    self.query_app(own, |app| app.query_ffi(path))
  }

  #[inline(always)]
  pub fn query_import(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    let own = self.own_query_import(host)?;
    self.query_app(own, |app| app.query_import(host))
  }

  // request: a sandbox never prompts, so what it gets is what it has, and
  // never more than the app has.

  #[inline(always)]
  pub fn request_read(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let own = self.own_request_read(path)?;
    self.query_app(own, |app| app.query_read(path))
  }

  #[inline(always)]
  pub fn request_write(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let own = self.own_request_write(path)?;
    self.query_app(own, |app| app.query_write(path))
  }

  #[inline(always)]
  pub fn request_net(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    let own = self.own_request_net(host)?;
    self.query_app(own, |app| app.query_net(host))
  }

  #[inline(always)]
  pub fn request_env(&self, var: Option<&str>) -> PermissionState {
    let own = self.own_request_env(var);
    match self
      .query_app::<std::convert::Infallible>(own, |app| Ok(app.query_env(var)))
    {
      Ok(state) => state,
    }
  }

  #[inline(always)]
  pub fn request_sys(
    &self,
    kind: Option<&str>,
  ) -> Result<PermissionState, SysDescriptorParseError> {
    let own = self.own_request_sys(kind)?;
    self.query_app(own, |app| app.query_sys(kind))
  }

  #[inline(always)]
  pub fn request_run(
    &self,
    cmd: Option<&str>,
  ) -> Result<PermissionState, RunDescriptorParseError> {
    let own = self.own_request_run(cmd)?;
    self.query_app(own, |app| app.query_run(cmd))
  }

  #[inline(always)]
  pub fn request_ffi(
    &self,
    path: Option<&str>,
  ) -> Result<PermissionState, PathResolveError> {
    let own = self.own_request_ffi(path)?;
    self.query_app(own, |app| app.query_ffi(path))
  }

  #[inline(always)]
  pub fn request_import(
    &self,
    host: Option<&str>,
  ) -> Result<PermissionState, NetDescriptorParseError> {
    let own = self.own_request_import(host)?;
    self.query_app(own, |app| app.query_import(host))
  }
}

const fn unit_permission_from_flag_bools(
  allow_flag: bool,
  deny_flag: bool,
  name: &'static str,
  description: &'static str,
  prompt: bool,
) -> UnitPermission {
  UnitPermission {
    name,
    description,
    state: if deny_flag {
      PermissionState::Denied
    } else if allow_flag {
      PermissionState::Granted
    } else {
      PermissionState::Prompt
    },
    prompt,
  }
}

fn global_from_option<T>(flag: Option<&Vec<T>>) -> bool {
  matches!(flag, Some(v) if v.is_empty())
}

#[derive(Debug, Eq, PartialEq)]
pub enum ChildUnitPermissionArg {
  Inherit,
  Granted,
  NotGranted,
}

impl<'de> Deserialize<'de> for ChildUnitPermissionArg {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: Deserializer<'de>,
  {
    struct ChildUnitPermissionArgVisitor;
    impl de::Visitor<'_> for ChildUnitPermissionArgVisitor {
      type Value = ChildUnitPermissionArg;

      fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("\"inherit\" or boolean")
      }

      fn visit_unit<E>(self) -> Result<ChildUnitPermissionArg, E>
      where
        E: de::Error,
      {
        Ok(ChildUnitPermissionArg::NotGranted)
      }

      fn visit_str<E>(self, v: &str) -> Result<ChildUnitPermissionArg, E>
      where
        E: de::Error,
      {
        if v == "inherit" {
          Ok(ChildUnitPermissionArg::Inherit)
        } else {
          Err(de::Error::invalid_value(de::Unexpected::Str(v), &self))
        }
      }

      fn visit_bool<E>(self, v: bool) -> Result<ChildUnitPermissionArg, E>
      where
        E: de::Error,
      {
        match v {
          true => Ok(ChildUnitPermissionArg::Granted),
          false => Ok(ChildUnitPermissionArg::NotGranted),
        }
      }
    }
    deserializer.deserialize_any(ChildUnitPermissionArgVisitor)
  }
}

#[derive(Debug, Eq, PartialEq)]
pub enum ChildUnaryPermissionArg {
  Inherit,
  Granted,
  NotGranted,
  GrantedList(Vec<String>),
}

impl<'de> Deserialize<'de> for ChildUnaryPermissionArg {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: Deserializer<'de>,
  {
    struct ChildUnaryPermissionArgVisitor;
    impl<'de> de::Visitor<'de> for ChildUnaryPermissionArgVisitor {
      type Value = ChildUnaryPermissionArg;

      fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("\"inherit\" or boolean or string[]")
      }

      fn visit_unit<E>(self) -> Result<ChildUnaryPermissionArg, E>
      where
        E: de::Error,
      {
        Ok(ChildUnaryPermissionArg::NotGranted)
      }

      fn visit_str<E>(self, v: &str) -> Result<ChildUnaryPermissionArg, E>
      where
        E: de::Error,
      {
        if v == "inherit" {
          Ok(ChildUnaryPermissionArg::Inherit)
        } else {
          Err(de::Error::invalid_value(de::Unexpected::Str(v), &self))
        }
      }

      fn visit_bool<E>(self, v: bool) -> Result<ChildUnaryPermissionArg, E>
      where
        E: de::Error,
      {
        match v {
          true => Ok(ChildUnaryPermissionArg::Granted),
          false => Ok(ChildUnaryPermissionArg::NotGranted),
        }
      }

      fn visit_seq<V>(
        self,
        mut v: V,
      ) -> Result<ChildUnaryPermissionArg, V::Error>
      where
        V: de::SeqAccess<'de>,
      {
        let mut granted_list = vec![];
        while let Some(value) = v.next_element::<String>()? {
          granted_list.push(value);
        }
        Ok(ChildUnaryPermissionArg::GrantedList(granted_list))
      }
    }
    deserializer.deserialize_any(ChildUnaryPermissionArgVisitor)
  }
}

/// Directly deserializable from JS worker and test permission options.
#[derive(Debug, Eq, PartialEq)]
pub struct ChildPermissionsArg {
  env: ChildUnaryPermissionArg,
  net: ChildUnaryPermissionArg,
  ffi: ChildUnaryPermissionArg,
  import: ChildUnaryPermissionArg,
  read: ChildUnaryPermissionArg,
  run: ChildUnaryPermissionArg,
  sys: ChildUnaryPermissionArg,
  write: ChildUnaryPermissionArg,
}

impl ChildPermissionsArg {
  pub fn inherit() -> Self {
    ChildPermissionsArg {
      env: ChildUnaryPermissionArg::Inherit,
      net: ChildUnaryPermissionArg::Inherit,
      ffi: ChildUnaryPermissionArg::Inherit,
      import: ChildUnaryPermissionArg::Inherit,
      read: ChildUnaryPermissionArg::Inherit,
      run: ChildUnaryPermissionArg::Inherit,
      sys: ChildUnaryPermissionArg::Inherit,
      write: ChildUnaryPermissionArg::Inherit,
    }
  }

  pub fn none() -> Self {
    ChildPermissionsArg {
      env: ChildUnaryPermissionArg::NotGranted,
      net: ChildUnaryPermissionArg::NotGranted,
      ffi: ChildUnaryPermissionArg::NotGranted,
      import: ChildUnaryPermissionArg::NotGranted,
      read: ChildUnaryPermissionArg::NotGranted,
      run: ChildUnaryPermissionArg::NotGranted,
      sys: ChildUnaryPermissionArg::NotGranted,
      write: ChildUnaryPermissionArg::NotGranted,
    }
  }
}

impl<'de> Deserialize<'de> for ChildPermissionsArg {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: Deserializer<'de>,
  {
    struct ChildPermissionsArgVisitor;
    impl<'de> de::Visitor<'de> for ChildPermissionsArgVisitor {
      type Value = ChildPermissionsArg;

      fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("\"inherit\" or \"none\" or object")
      }

      fn visit_unit<E>(self) -> Result<ChildPermissionsArg, E>
      where
        E: de::Error,
      {
        Ok(ChildPermissionsArg::inherit())
      }

      fn visit_str<E>(self, v: &str) -> Result<ChildPermissionsArg, E>
      where
        E: de::Error,
      {
        if v == "inherit" {
          Ok(ChildPermissionsArg::inherit())
        } else if v == "none" {
          Ok(ChildPermissionsArg::none())
        } else {
          Err(de::Error::invalid_value(de::Unexpected::Str(v), &self))
        }
      }

      fn visit_map<V>(self, mut v: V) -> Result<ChildPermissionsArg, V::Error>
      where
        V: de::MapAccess<'de>,
      {
        let mut child_permissions_arg = ChildPermissionsArg::none();
        while let Some((key, value)) =
          v.next_entry::<String, serde_json::Value>()?
        {
          if key == "env" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.env = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.env) {e}"))
            })?;
          } else if key == "net" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.net = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.net) {e}"))
            })?;
          } else if key == "ffi" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.ffi = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.ffi) {e}"))
            })?;
          } else if key == "import" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.import = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.import) {e}"))
            })?;
          } else if key == "read" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.read = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.read) {e}"))
            })?;
          } else if key == "run" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.run = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.run) {e}"))
            })?;
          } else if key == "sys" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.sys = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.sys) {e}"))
            })?;
          } else if key == "write" {
            let arg = serde_json::from_value::<ChildUnaryPermissionArg>(value);
            child_permissions_arg.write = arg.map_err(|e| {
              de::Error::custom(format!("(ende.permissions.write) {e}"))
            })?;
          } else {
            return Err(de::Error::custom("unknown permission name"));
          }
        }
        Ok(child_permissions_arg)
      }
    }
    deserializer.deserialize_any(ChildPermissionsArgVisitor)
  }
}

/// Parses and normalizes permissions.
///
/// This trait is necessary because this crate doesn't have access
/// to the file system.
pub trait PermissionDescriptorParser: Debug + Send + Sync {
  fn parse_read_descriptor(
    &self,
    text: &str,
  ) -> Result<ReadDescriptor, PathResolveError>;

  fn parse_write_descriptor(
    &self,
    text: &str,
  ) -> Result<WriteDescriptor, PathResolveError>;

  fn parse_net_descriptor(
    &self,
    text: &str,
  ) -> Result<NetDescriptor, NetDescriptorParseError>;

  fn parse_net_descriptor_from_url(
    &self,
    url: &Url,
  ) -> Result<NetDescriptor, NetDescriptorFromUrlParseError> {
    NetDescriptor::from_url(url)
  }

  fn parse_import_descriptor(
    &self,
    text: &str,
  ) -> Result<ImportDescriptor, NetDescriptorParseError>;

  fn parse_import_descriptor_from_url(
    &self,
    url: &Url,
  ) -> Result<ImportDescriptor, NetDescriptorFromUrlParseError> {
    ImportDescriptor::from_url(url)
  }

  fn parse_env_descriptor(
    &self,
    text: &str,
  ) -> Result<EnvDescriptor, EnvDescriptorParseError>;

  fn parse_sys_descriptor(
    &self,
    text: &str,
  ) -> Result<SysDescriptor, SysDescriptorParseError>;

  fn parse_allow_run_descriptor(
    &self,
    text: &str,
  ) -> Result<AllowRunDescriptorParseResult, RunDescriptorParseError>;

  fn parse_deny_run_descriptor(
    &self,
    text: &str,
  ) -> Result<DenyRunDescriptor, PathResolveError>;

  fn parse_ffi_descriptor(
    &self,
    text: &str,
  ) -> Result<FfiDescriptor, PathResolveError>;

  // queries

  fn parse_path_query<'a>(
    &self,
    path: Cow<'a, Path>,
  ) -> Result<PathQueryDescriptor<'a>, PathResolveError>;

  fn parse_special_file_descriptor<'a>(
    &self,
    path: PathQueryDescriptor<'a>,
  ) -> Result<SpecialFilePathQueryDescriptor<'a>, PathResolveError>;

  fn parse_net_query(
    &self,
    text: &str,
  ) -> Result<NetDescriptor, NetDescriptorParseError>;

  fn parse_run_query<'a>(
    &self,
    requested: &'a str,
  ) -> Result<RunQueryDescriptor<'a>, RunDescriptorParseError>;
}

static IS_STANDALONE: AtomicFlag = AtomicFlag::lowered();
static IS_DESKTOP: AtomicFlag = AtomicFlag::lowered();

pub fn mark_standalone() {
  IS_STANDALONE.raise();
}

/// Marks the process as a standalone desktop app (built by `ende desktop`),
/// which [`mark_standalone`] implies.
pub fn mark_desktop() {
  IS_STANDALONE.raise();
  IS_DESKTOP.raise();
}

pub fn is_standalone() -> bool {
  IS_STANDALONE.is_raised()
}

/// The `ende` subcommand that built the running standalone app, if this is
/// one.
pub(crate) fn standalone_subcommand() -> Option<&'static str> {
  if IS_DESKTOP.is_raised() {
    Some("desktop")
  } else {
    is_standalone().then_some("compile")
  }
}

/// Whether `host` is a subdomain of `localhost`, such as `app.localhost`.
///
/// RFC 6761 section 6.3 reserves these names for the loopback address, and
/// browsers resolve them like `localhost`. Not every system resolver does
/// (glibc without nss-myhostname sends them to DNS), so Ende resolves
/// `localhost` in their place.
pub fn is_localhost_subdomain(host: &str) -> bool {
  let name = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
  name.len() > ".localhost".len() && name.ends_with(".localhost")
}

#[cfg(test)]
mod tests {
  use std::net::Ipv4Addr;

  use fqdn::fqdn;
  use prompter::tests::*;
  use serde_json::json;
  use sys_traits::EnvCurrentDir;

  use super::*;
  use crate::prompter::set_prompter;

  #[test]
  fn broker_can_only_narrow_an_extensions_permissions() {
    // The app's thread: the broker decides.
    assert_eq!(
      broker_decision(Some(BrokerResponse::Allow), false),
      BrokerDecision::Allow
    );
    // An extension's thread: an allow falls back to the extension's own
    // permissions; a deny still denies.
    assert_eq!(
      broker_decision(Some(BrokerResponse::Allow), true),
      BrokerDecision::OwnState
    );
    assert_eq!(
      broker_decision(Some(BrokerResponse::Deny { message: None }), true),
      BrokerDecision::Deny { message: None }
    );
    assert_eq!(broker_decision(None, true), BrokerDecision::OwnState);
  }

  fn container(options: PermissionsOptions) -> PermissionsContainer {
    let parser = TestPermissionDescriptorParser;
    let permissions = Permissions::from_options(&parser, &options).unwrap();
    PermissionsContainer::new(Arc::new(parser), permissions)
  }

  /// Runs `f` on a fresh thread labelled as the sandbox of `rule`, as a
  /// sandbox's worker thread is.
  fn on_sandbox_thread<T: Send + 'static>(
    rule: &str,
    f: impl FnOnce() -> T + Send + 'static,
  ) -> T {
    let rule = rule.to_string();
    std::thread::spawn(move || {
      set_thread_sandbox_label(Some(rule));
      f()
    })
    .join()
    .unwrap()
  }

  #[test]
  fn may_read_leaves_out_denied_and_ignored_paths_and_their_contents() {
    let perms = container(PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(vec!["/watched/secret".to_string()]),
      ignore_read: Some(vec!["/watched/ignored".to_string()]),
      ..Default::default()
    });
    assert!(!perms.may_read(Path::new("/watched/secret")));
    assert!(!perms.may_read(Path::new("/watched/secret/a.txt")));
    assert!(!perms.may_read(Path::new("/watched/ignored/a.txt")));
    // The folder that holds them, and what is beside them, stay readable.
    assert!(perms.may_read(Path::new("/watched")));
    assert!(perms.may_read(Path::new("/watched/public/a.txt")));
    assert!(perms.may_read(Path::new("/watched/secret2")));
  }

  #[test]
  fn may_read_leaves_out_a_refused_prompt() {
    let parser = TestPermissionDescriptorParser;
    let perms = container(PermissionsOptions {
      allow_read: Some(vec!["/watched".to_string()]),
      ..Default::default()
    });
    let secret = parser
      .parse_path_query(Cow::Borrowed(Path::new("/watched/secret")))
      .unwrap()
      .into_read();
    perms
      .inner
      .lock()
      .read
      .insert_prompt_denied(Some(secret.as_deny()));
    assert!(!perms.may_read(Path::new("/watched/secret")));
    assert!(perms.may_read(Path::new("/watched/public")));
  }

  #[test]
  fn may_read_leaves_out_a_path_that_would_prompt() {
    let perms = container(PermissionsOptions {
      allow_read: Some(vec!["/watched".to_string()]),
      ..Default::default()
    });
    assert!(!perms.may_read(Path::new("/elsewhere/a.txt")));
  }

  #[test]
  fn may_read_leaves_out_a_revoked_path() {
    let perms = container(PermissionsOptions {
      allow_read: Some(vec![
        "/watched".to_string(),
        "/watched/public".to_string(),
      ]),
      ..Default::default()
    });
    perms.revoke_read(Some("/watched/secret")).unwrap();
    assert!(!perms.may_read(Path::new("/watched/secret/a.txt")));
    assert!(perms.may_read(Path::new("/watched/public/a.txt")));
  }

  #[test]
  fn may_read_follows_the_app_a_sandbox_is_chained_to() {
    let app = AppPermissions::new(container(PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(vec!["/watched/secret".to_string()]),
      ..Default::default()
    }));
    let sandbox = container(PermissionsOptions {
      allow_read: Some(vec![]),
      ..Default::default()
    })
    .chained_to(app);
    assert!(!sandbox.may_read(Path::new("/watched/secret/a.txt")));
    assert!(sandbox.may_read(Path::new("/watched/public/a.txt")));
  }

  #[test]
  fn read_may_be_narrowed_by_a_deny_an_ignore_a_refused_prompt_or_a_revoke() {
    let granted = || {
      container(PermissionsOptions {
        allow_read: Some(vec!["/watched".to_string()]),
        ..Default::default()
      })
    };
    assert!(!granted().read_may_be_narrowed());

    let revoked = granted();
    revoked.revoke_read(Some("/watched/secret")).unwrap();
    assert!(revoked.read_may_be_narrowed());

    let denied = container(PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(vec!["/watched/secret".to_string()]),
      ..Default::default()
    });
    assert!(denied.read_may_be_narrowed());

    let ignored = container(PermissionsOptions {
      allow_read: Some(vec![]),
      ignore_read: Some(vec!["/watched/secret".to_string()]),
      ..Default::default()
    });
    assert!(ignored.read_may_be_narrowed());

    // In the app a sandbox is chained to, too.
    assert!(
      granted()
        .chained_to(AppPermissions::new(denied))
        .read_may_be_narrowed()
    );
  }

  #[test]
  fn a_denial_the_manifests_cause_names_the_manifest() {
    let app = AppPermissions::new(container(PermissionsOptions {
      allow_env: Some(vec![]),
      allow_read: Some(vec![]),
      allow_net: Some(vec![]),
      ..Default::default()
    }));
    let grant = PermissionsOptions {
      allow_env: Some(vec![]),
      allow_read: Some(vec![]),
      ..Default::default()
    };
    // One entry's manifest asks for read only, the other's for nothing.
    let read_only = PermissionsOptions {
      allow_read: Some(vec![]),
      ..Default::default()
    };
    let sandbox = container(read_only.clone())
      .chained_to(app)
      .with_manifest_narrowing(ManifestNarrowing::new(
        container(grant.clone()),
        vec![
          ("./vendor/m/mod.ts".to_string(), container(read_only)),
          (
            "./vendor/m/other.ts".to_string(),
            container(PermissionsOptions::default()),
          ),
        ],
      ));
    let (env, read, net) = on_sandbox_thread("./vendor/m/", {
      let sandbox = sandbox.clone();
      move || {
        (
          sandbox.check_env("HOME").unwrap_err().to_string(),
          sandbox.check_read_all("test").is_ok(),
          sandbox
            .clone()
            .check_net(&("example.com", None), "test")
            .unwrap_err()
            .to_string(),
        )
      }
    });
    assert_eq!(
      env,
      "./vendor/m/: Requires env access to \"HOME\", which the manifests of ./vendor/m/mod.ts and ./vendor/m/other.ts don't request. isolate[\"./vendor/m/\"]'s grant in ende.json allows it, but a sandbox gets only what its packages' manifests ask for"
    );
    // Read isn't narrowed by the manifests here, so it's allowed.
    assert!(read);
    // What the grant itself lacks still points at the grant.
    assert_eq!(
      net,
      "./vendor/m/: Requires net access to \"example.com\"; grant it in ende.json under isolate[\"./vendor/m/\"].permissions.net"
    );
  }

  #[test]
  fn sandbox_checks_its_grant_and_the_apps_live_container() {
    let app_container = container(PermissionsOptions {
      allow_read: Some(vec![]),
      allow_env: Some(vec!["HOME".to_string()]),
      prompt: true,
      ..Default::default()
    });
    let app = AppPermissions::new(app_container.clone());
    // Granted read and env (all of it), but not net.
    let sandbox = container(PermissionsOptions {
      allow_read: Some(vec![]),
      allow_env: Some(vec![]),
      ..Default::default()
    })
    .chained_to(app.clone());
    let (read_ok, env_home_ok, env_other, net) =
      on_sandbox_thread("jsr:@a/b", {
        let mut sandbox = sandbox.clone();
        move || {
          (
            sandbox.check_read_all("test").is_ok(),
            sandbox.check_env("HOME").is_ok(),
            sandbox.check_env("PATH").unwrap_err().to_string(),
            sandbox
              .check_net(&("example.com", None), "test")
              .unwrap_err()
              .to_string(),
          )
        }
      });
    assert!(read_ok);
    assert!(env_home_ok);
    // The grant allows it, the app doesn't: never more than the app, and no
    // prompt although the app's container would prompt.
    assert_eq!(
      env_other,
      "jsr:@a/b: Requires env access to \"PATH\", which the app itself isn't allowed. isolate[\"jsr:@a/b\"] can only narrow the app's permissions; run again with the --allow-env flag"
    );
    // The grant doesn't allow it: the denial names the rule.
    assert_eq!(
      net,
      "jsr:@a/b: Requires net access to \"example.com\"; grant it in ende.json under isolate[\"jsr:@a/b\"].permissions.net"
    );

    // The app revokes read after the sandbox started: the sandbox loses it.
    app_container.revoke_read(None).unwrap();
    let read_after_revoke = on_sandbox_thread("jsr:@a/b", {
      let sandbox = sandbox.clone();
      move || sandbox.check_read_all("test").unwrap_err().to_string()
    });
    assert!(
      read_after_revoke.contains("which the app itself isn't allowed"),
      "{read_after_revoke}"
    );
    // A revoke in the sandbox narrows only the sandbox.
    sandbox.revoke_env(None);
    assert_eq!(
      app_container.query_env(Some("HOME")),
      PermissionState::Granted
    );
    assert_eq!(sandbox.query_env(Some("HOME")), PermissionState::Prompt);
  }

  #[test]
  fn sandbox_queries_and_requests_never_exceed_the_app() {
    let app_container = container(PermissionsOptions {
      allow_env: Some(vec!["HOME".to_string()]),
      prompt: true,
      ..Default::default()
    });
    let sandbox = container(PermissionsOptions {
      allow_env: Some(vec![]),
      ..Default::default()
    })
    .chained_to(AppPermissions::new(app_container));
    assert_eq!(sandbox.query_env(Some("HOME")), PermissionState::Granted);
    // The app would prompt; a sandbox can't, so it's denied.
    assert_eq!(sandbox.query_env(Some("PATH")), PermissionState::Denied);
    assert_eq!(sandbox.request_env(Some("PATH")), PermissionState::Denied);
    // Neither grants net; a sandbox can't prompt for it either.
    assert_eq!(sandbox.query_net(None).unwrap(), PermissionState::Denied);
  }

  #[test]
  fn sandbox_queries_report_the_narrower_of_partial_grants() {
    // The sandbox may read everything but /secret: a partial grant.
    let options = PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(vec!["/secret".to_string()]),
      ..Default::default()
    };
    assert_eq!(
      container(options.clone()).query_read(None).unwrap(),
      PermissionState::GrantedPartial
    );
    // Chained to an app that may read nothing, it reports the app's answer.
    let app = AppPermissions::new(container(PermissionsOptions::default()));
    let sandbox = container(options).chained_to(app.clone());
    assert_eq!(sandbox.query_read(None).unwrap(), PermissionState::Denied);
    assert_eq!(
      sandbox.query_read(Some("/data")).unwrap(),
      PermissionState::Denied
    );
    // Once the app may read everything, the sandbox's own partial grant.
    app.set(container(PermissionsOptions {
      allow_read: Some(vec![]),
      ..Default::default()
    }));
    assert_eq!(
      sandbox.query_read(None).unwrap(),
      PermissionState::GrantedPartial
    );
    assert_eq!(
      sandbox.query_read(Some("/data")).unwrap(),
      PermissionState::Granted
    );
  }

  #[test]
  fn sandbox_workers_and_swapped_app_containers_stay_chained() {
    let app = AppPermissions::new(container(PermissionsOptions {
      allow_env: Some(vec![]),
      ..Default::default()
    }));
    let sandbox = container(PermissionsOptions {
      allow_env: Some(vec![]),
      ..Default::default()
    })
    .chained_to(app.clone());
    // A worker the sandbox starts is narrowed from it, and stays chained.
    let child = sandbox
      .create_child_permissions(ChildPermissionsArg::inherit())
      .unwrap();
    assert!(child.check_env("HOME").is_ok());
    // `ende test` swaps the app's container while a test narrows it.
    app.set(container(PermissionsOptions::default()));
    assert!(sandbox.check_env("HOME").is_err());
    assert!(child.check_env("HOME").is_err());
    assert!(sandbox.deep_clone().check_env("HOME").is_err());
  }

  /// A panic while the guard's lock is held must not empty the guard.
  #[test]
  fn a_poisoned_guard_lock_still_denies_protected_writes() {
    let dir = PathBuf::from(root_path("/poisoned-guard"));
    let protected = dir.join("vendor");
    let lock: GuardLock = std::sync::RwLock::new(Some(std::sync::Arc::new(
      prepare_guard(&LabelledWriteGuard {
        protected: vec![protected.clone()],
        ..Default::default()
      }),
    )));
    std::thread::scope(|scope| {
      let poisoner = scope.spawn(|| {
        let _held = lock.write().unwrap();
        panic!("poisoning the guard lock on purpose");
      });
      assert!(poisoner.join().is_err());
    });
    assert!(lock.is_poisoned());
    let guard = read_prepared_guard(&lock)
      .expect("the guard is lost when its lock is poisoned");
    let label = ThreadLabel::Sandbox("mine".to_string());
    let denied = rename_denial(&label, &guard, &dir.join("a"), &protected);
    assert!(denied.is_err(), "a write to a protected path was allowed");
  }

  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_labelled_rename_moves_nothing_that_configures_the_app() {
    let dir = std::env::temp_dir()
      .join(format!("ende-labelled-rename-{}", std::process::id()));
    let staged = dir.join("staged");
    std::fs::create_dir_all(staged.join("deep")).unwrap();
    std::fs::write(staged.join("deep").join("Ende.JSON"), "{}").unwrap();
    let plain = dir.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(plain.join("a.txt"), "a").unwrap();
    // A protected folder that doesn't exist yet, under a missing parent.
    let cache = dir.join("cache");
    let guard = prepare_guard(&LabelledWriteGuard {
      protected: vec![cache.join("ende")],
      own_folders: vec![(
        ThreadLabel::Sandbox("other".to_string()),
        vec![dir.join("other")],
      )],
      ..Default::default()
    });
    let label = ThreadLabel::Sandbox("mine".to_string());
    let rename = |from: &Path, to: &Path| {
      rename_denial(&label, &guard, from, to)
        .map(drop)
        .map_err(|err| err.to_string())
    };
    // A config name at any depth, in any case, stays where it is.
    let config = rename(&staged, &dir.join("member")).unwrap_err();
    assert!(config.contains("Ende.JSON"), "{config}");
    // Nothing is staged onto the missing parent of a protected folder.
    let onto = rename(&plain, &cache).unwrap_err();
    assert!(onto.contains("holds"), "{onto}");
    // Nor is another label's folder moved, or moved onto.
    assert!(rename(&dir, &dir.join("elsewhere")).is_err());
    // Anything else moves.
    assert_eq!(rename(&plain, &dir.join("moved")), Ok(()));
    // Code moves within its own folder, but not out of it.
    let own = dir.join("mine");
    std::fs::create_dir_all(own.join("gen")).unwrap();
    std::fs::write(own.join("gen").join("a.JS"), "").unwrap();
    let guard = prepare_guard(&LabelledWriteGuard {
      own_folders: vec![(label.clone(), vec![own.clone()])],
      ..Default::default()
    });
    let rename = |from: &Path, to: &Path| {
      rename_denial(&label, &guard, from, to)
        .map(drop)
        .map_err(|err| err.to_string())
    };
    assert_eq!(rename(&own.join("gen"), &own.join("gen2")), Ok(()));
    let out = rename(&own.join("gen"), &dir.join("gen")).unwrap_err();
    assert!(out.contains("a.JS"), "{out}");
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      let tool = own.join("tool");
      std::fs::write(&tool, "").unwrap();
      std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))
        .unwrap();
      assert!(rename(&tool, &dir.join("tool")).is_err());
      assert_eq!(rename(&tool, &own.join("tool2")), Ok(()));
    }
    // The app's own thread isn't checked here.
    assert!(check_labelled_rename(None, &staged, &cache).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
  }

  #[test]
  fn code_file_names_are_folded_as_a_file_system_would() {
    for name in [
      "a.ts",
      "a.TSX",
      "a.d.ts",
      "a.mjs",
      "a.CJS",
      "a.json",
      "a.jsonc",
      "a.wasm",
      "a.tſ",
      "a.js.",
      "a.js ",
      "a.js:stream",
    ] {
      assert!(is_code_file_name(Path::new(name)), "{name}");
    }
    // Native libraries, versioned shared objects included.
    for name in [
      "libx.dylib",
      "libx.so",
      "libx.SO.1",
      "libx.so.1.2.3",
      "x.dll",
      "addon.node",
      "libx.so.",
    ] {
      assert!(is_code_file_name(Path::new(name)), "{name}");
    }
    for name in [
      "a.txt",
      "a.json5",
      "a.css",
      "a.md",
      "a.map",
      "a",
      "js",
      "so.1",
      "libx.so.x",
    ] {
      assert!(!is_code_file_name(Path::new(name)), "{name}");
    }
    // The app's own thread is never checked; a mode without an executable
    // bit never is either.
    assert!(check_labelled_mode(None, None, 0o755).is_ok());
    let label = ThreadLabel::Sandbox("mine".to_string());
    assert!(check_labelled_mode(Some(&label), None, 0o644).is_ok());
    // An unknown path fails closed on Unix; Windows has no executable bit.
    assert_eq!(
      check_labelled_mode(Some(&label), None, 0o755).is_err(),
      cfg!(unix)
    );
  }

  #[test]
  fn a_nested_sandbox_never_exceeds_the_one_that_imports_it() {
    let app_container = container(PermissionsOptions {
      allow_env: Some(vec![]),
      ..Default::default()
    });
    let app = AppPermissions::new(app_container);
    let outer = container(PermissionsOptions {
      allow_env: Some(vec!["HOME".to_string(), "USER".to_string()]),
      ..Default::default()
    })
    .chained_to(app);
    let inner = container(PermissionsOptions {
      allow_env: Some(vec!["HOME".to_string(), "PATH".to_string()]),
      ..Default::default()
    })
    .chained_to(AppPermissions::enclosing(
      outer.clone(),
      "outer".to_string(),
    ));
    assert_eq!(inner.enclosing_sandboxes(), vec!["outer".to_string()]);
    assert!(outer.enclosing_sandboxes().is_empty());
    let (home, path, user) = on_sandbox_thread("inner", {
      let inner = inner.clone();
      move || {
        (
          inner.check_env("HOME").is_ok(),
          inner.check_env("PATH").unwrap_err().to_string(),
          inner.check_env("USER").unwrap_err().to_string(),
        )
      }
    });
    assert!(home);
    // Its grant allows it, the outer sandbox's doesn't.
    assert_eq!(
      path,
      "inner: Requires env access to \"PATH\", which isolate[\"outer\"] isn't allowed. isolate[\"inner\"] is imported from inside the sandbox of isolate[\"outer\"], so it can only narrow that sandbox's permissions; grant it in ende.json under isolate[\"outer\"].permissions.env too"
    );
    // The outer grant doesn't come back through the chain.
    assert_eq!(
      user,
      "inner: Requires env access to \"USER\"; grant it in ende.json under isolate[\"inner\"].permissions.env"
    );
    // The outer sandbox's revoke reaches the one nested in it, and a query
    // there reports the narrower state.
    outer.revoke_env(Some("HOME"));
    assert_eq!(inner.query_env(Some("HOME")), PermissionState::Denied);
    assert!(on_sandbox_thread("inner", move || inner
      .check_env("HOME")
      .is_err()));
  }

  #[test]
  fn a_root_carries_its_openers_authority_into_sandboxes_only() {
    let app_container = container(PermissionsOptions {
      allow_write: Some(vec![]),
      deny_write: Some(vec!["/out/x".to_string()]),
      ..Default::default()
    });
    let app = AppPermissions::new(app_container.clone());
    let sandbox = container(PermissionsOptions {
      deny_write: Some(vec!["/out/protected".to_string()]),
      ..Default::default()
    })
    .chained_to(app.clone());
    let opened_by_app = app_container.handle_authority();
    // Off a sandbox's thread (the app, its workers, an extension) a root
    // carries no authority.
    assert!(sandbox.through_handle(&opened_by_app).is_none());
    let results = on_sandbox_thread("./vendor/none/", {
      let sandbox = sandbox.clone();
      move || {
        let handle = sandbox.through_handle(&opened_by_app).unwrap();
        let write = |path: &str| {
          handle
            .check_open(
              Cow::Owned(PathBuf::from(path)),
              OpenAccessKind::WriteNoFollow,
              Some("test"),
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
        };
        (write("/out/a"), write("/out/x"), write("/out/protected"))
      }
    });
    // The sandbox's own grant is empty: the root's authority decides.
    assert_eq!(results.0, Ok(()));
    // The app's deny rule still applies through the root.
    assert!(
      results.1.as_ref().unwrap_err().contains(
        "through an Ende.Root, which is denied to the code that opened the root"
      ),
      "{results:?}"
    );
    // What the sandbox's own deny list holds stays denied.
    assert!(
      results
        .2
        .as_ref()
        .unwrap_err()
        .contains("which is denied to this sandbox whatever the root allows"),
      "{results:?}"
    );

    // A root opened by something wider than the app (an extension) never
    // gets more than the app through a sandbox.
    let wider = container(PermissionsOptions {
      allow_env: Some(vec![]),
      allow_write: Some(vec![]),
      ..Default::default()
    })
    .handle_authority();
    app.set(container(PermissionsOptions::default()));
    let denied = on_sandbox_thread("./vendor/none/", move || {
      sandbox
        .through_handle(&wider)
        .unwrap()
        .check_open(
          Cow::Owned(PathBuf::from("/out/a")),
          OpenAccessKind::WriteNoFollow,
          Some("test"),
        )
        .map(|_| ())
        .map_err(|err| err.to_string())
    });
    assert!(
      denied
        .as_ref()
        .unwrap_err()
        .contains("which the app itself isn't allowed"),
      "{denied:?}"
    );
  }

  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn labelled_threads_match_allow_rules_by_real_path_too() {
    let dir = std::env::temp_dir()
      .join(format!("ende-allow-real-{}", std::process::id()));
    let folder = dir.join("pkg");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("own.txt"), "own").unwrap();
    std::fs::write(dir.join("secret.txt"), "secret").unwrap();
    std::os::unix::fs::symlink("..", folder.join("data")).unwrap();
    let folder = std::fs::canonicalize(&folder).unwrap();
    let options = PermissionsOptions {
      allow_read: Some(vec![folder.to_string_lossy().into_owned()]),
      ..Default::default()
    };
    let own = folder.join("own.txt");
    let through_link = folder.join("data").join("secret.txt");
    // The app's thread keeps the as-written semantics.
    let app = container(options.clone());
    assert!(
      app.query_read(through_link.to_str()).unwrap()
        == PermissionState::Granted
    );
    let (own_ok, link_ok) = on_sandbox_thread("./pkg/", move || {
      let sandbox = container(options);
      (
        sandbox.query_read(own.to_str()).unwrap(),
        sandbox.query_read(through_link.to_str()).unwrap(),
      )
    });
    assert_eq!(own_ok, PermissionState::Granted);
    assert_ne!(link_ok, PermissionState::Granted);
    std::fs::remove_dir_all(&dir).unwrap();
  }

  #[test]
  fn config_names_match_every_spelling_a_file_system_may_fold() {
    for name in [
      "ende.json",
      "ENDE.JSONC",
      "Deno.Json",
      "deno.lock",
      "ende.j\u{17F}on",
      "ende.loc\u{212A}",
      "ende.json.",
      "ende.json .",
      "ende.json:stream",
      "ende.lock::$DATA",
    ] {
      assert!(
        is_config_name(Path::new("dir").join(name).as_path()),
        "{name}"
      );
    }
    for name in ["ende.json5", "my-ende.json", "data.json", "ende", "lock"] {
      assert!(
        !is_config_name(Path::new("dir").join(name).as_path()),
        "{name}"
      );
    }
  }

  #[test]
  fn paths_are_compared_as_a_case_folding_file_system_would() {
    let within =
      |path: &str, base: &str| path_within(Path::new(path), Path::new(base));
    assert!(within("/app/OUT/x.ts", "/app/out"));
    assert!(within("/app/o\u{17F}t/x.ts", "/app/ost"));
    assert!(within("/app/out", "/app/out"));
    assert!(!within("/app/output/x.ts", "/app/out"));
    assert!(!within("/app", "/app/out"));
  }

  #[test]
  fn sandbox_denials_say_why() {
    let sandbox = container(PermissionsOptions {
      allow_write: Some(vec![]),
      deny_write: Some(vec!["/app/src/data.txt".to_string()]),
      ..Default::default()
    })
    .chained_to(AppPermissions::new(PermissionsContainer::allow_all(
      Arc::new(TestPermissionDescriptorParser),
    )));
    let denied = on_sandbox_thread("./vendor/", move || {
      sandbox
        .check_write(Cow::Borrowed(Path::new("/app/src/data.txt")), "test")
        .unwrap_err()
        .to_string()
    });
    assert_eq!(
      denied,
      "./vendor/: Requires write access to \"/app/src/data.txt\", which is denied to this sandbox: by a deny list in isolate[\"./vendor/\"].permissions, or because no sandbox may write the app's config, lockfile, vendor folder, module cache or code"
    );
  }

  #[test]
  fn permission_errors_name_the_subcommand_that_built_the_app() {
    assert_eq!(
      permission_flag_hint("env", None),
      "run again with the --allow-env flag"
    );
    assert_eq!(
      permission_flag_hint("env", Some("compile")),
      "specify the required permissions during compilation using `ende compile --allow-env`"
    );
    assert_eq!(
      permission_flag_hint("write", Some("desktop")),
      "specify the required permissions during compilation using `ende desktop --allow-write`"
    );
  }

  // Creates vector of strings, Vec<String>
  macro_rules! svec {
      ($($x:expr),*) => (vec![$($x.to_string()),*]);
  }

  #[derive(Debug, Clone)]
  struct TestPermissionDescriptorParser;

  impl TestPermissionDescriptorParser {
    fn join_path_with_root(&self, path: &str) -> PathDescriptor {
      let path = if path.starts_with("C:\\") {
        PathBuf::from(path)
      } else {
        PathBuf::from("/").join(path)
      };
      let cmp_path = comparison_path(&path);
      PathDescriptor {
        path,
        cmp_path,
        requested: None,
        is_windows_device_path: false,
        real_at_start: None,
        leaf_at_start: None,
      }
    }
  }

  impl PermissionDescriptorParser for TestPermissionDescriptorParser {
    fn parse_read_descriptor(
      &self,
      text: &str,
    ) -> Result<ReadDescriptor, PathResolveError> {
      Ok(ReadDescriptor(self.join_path_with_root(text)))
    }

    fn parse_write_descriptor(
      &self,
      text: &str,
    ) -> Result<WriteDescriptor, PathResolveError> {
      Ok(WriteDescriptor(self.join_path_with_root(text)))
    }

    fn parse_net_descriptor(
      &self,
      text: &str,
    ) -> Result<NetDescriptor, NetDescriptorParseError> {
      NetDescriptor::parse_for_list(text)
    }

    fn parse_import_descriptor(
      &self,
      text: &str,
    ) -> Result<ImportDescriptor, NetDescriptorParseError> {
      ImportDescriptor::parse_for_list(text)
    }

    fn parse_env_descriptor(
      &self,
      text: &str,
    ) -> Result<EnvDescriptor, EnvDescriptorParseError> {
      Ok(EnvDescriptor::new(Cow::Borrowed(text)))
    }

    fn parse_sys_descriptor(
      &self,
      text: &str,
    ) -> Result<SysDescriptor, SysDescriptorParseError> {
      SysDescriptor::parse(text.to_string())
    }

    fn parse_allow_run_descriptor(
      &self,
      text: &str,
    ) -> Result<AllowRunDescriptorParseResult, RunDescriptorParseError> {
      Ok(AllowRunDescriptorParseResult::Descriptor(
        AllowRunDescriptor(self.join_path_with_root(text)),
      ))
    }

    fn parse_deny_run_descriptor(
      &self,
      text: &str,
    ) -> Result<DenyRunDescriptor, PathResolveError> {
      if text.contains("/") {
        Ok(DenyRunDescriptor::Path(self.join_path_with_root(text)))
      } else {
        Ok(DenyRunDescriptor::Name(text.to_string()))
      }
    }

    fn parse_ffi_descriptor(
      &self,
      text: &str,
    ) -> Result<FfiDescriptor, PathResolveError> {
      Ok(FfiDescriptor(self.join_path_with_root(text)))
    }

    fn parse_path_query<'a>(
      &self,
      path: Cow<'a, Path>,
    ) -> Result<PathQueryDescriptor<'a>, PathResolveError> {
      let cmp_path = comparison_path(&path);
      Ok(PathQueryDescriptor {
        path,
        cmp_path,
        requested: None,
        is_windows_device_path: false,
        real: None,
        real_keeps_leaf: false,
      })
    }

    fn parse_net_query(
      &self,
      text: &str,
    ) -> Result<NetDescriptor, NetDescriptorParseError> {
      NetDescriptor::parse_for_query(text)
    }

    fn parse_run_query<'a>(
      &self,
      requested: &'a str,
    ) -> Result<RunQueryDescriptor<'a>, RunDescriptorParseError> {
      RunQueryDescriptor::parse(requested, &sys_traits::impls::RealSys)
        .map_err(Into::into)
    }

    fn parse_special_file_descriptor<'a>(
      &self,
      path: PathQueryDescriptor<'a>,
    ) -> Result<SpecialFilePathQueryDescriptor<'a>, PathResolveError> {
      Ok(SpecialFilePathQueryDescriptor {
        path: path.path,
        requested: None,
        canonicalized: false,
        fully_resolved: false,
      })
    }
  }

  fn narrow(
    opts: &mut PermissionsOptions,
    env: &[(&str, &str)],
  ) -> Result<(), NarrowPermissionsError> {
    opts.narrow_from_env(&TestPermissionDescriptorParser, |name| {
      env
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.into())
    })
  }

  #[test]
  fn narrow_from_env_unset_keeps_compiled() {
    let compiled = PermissionsOptions {
      allow_read: Some(svec!["/srv"]),
      allow_env: Some(vec![]),
      ..Default::default()
    };
    let mut opts = compiled.clone();
    narrow(&mut opts, &[]).unwrap();
    assert_eq!(opts, compiled);
  }

  #[test]
  fn narrow_from_env_replaces_allow_list() {
    let mut opts = PermissionsOptions {
      allow_read: Some(svec!["/srv"]),
      deny_read: Some(svec!["/srv/secret"]),
      allow_net: Some(vec![]),
      ..Default::default()
    };
    narrow(
      &mut opts,
      &[
        ("ENDE_ALLOW_READ", "/srv/work,/srv/data"),
        ("ENDE_ALLOW_NET", "eol.example.com:443"),
      ],
    )
    .unwrap();
    assert_eq!(opts.allow_read, Some(svec!["/srv/work", "/srv/data"]));
    assert_eq!(opts.deny_read, Some(svec!["/srv/secret"]));
    assert_eq!(opts.allow_net, Some(svec!["eol.example.com:443"]));
  }

  #[test]
  fn narrow_from_env_empty_value_means_no_access() {
    // `Some(vec![])` would mean all access, so this must become `None`.
    let mut opts = PermissionsOptions {
      allow_env: Some(vec![]),
      allow_read: Some(svec!["/srv"]),
      ..Default::default()
    };
    narrow(
      &mut opts,
      &[
        ("ENDE_ALLOW_ENV", ""),
        ("ENDE_ALLOW_READ", ""),
        ("ENDE_ALLOW_NET", ""),
      ],
    )
    .unwrap();
    assert_eq!(opts.allow_env, None);
    assert_eq!(opts.allow_read, None);
    assert_eq!(opts.allow_net, None);
  }

  #[test]
  fn narrow_from_env_refuses_widening() {
    let compiled = PermissionsOptions {
      allow_read: Some(svec!["/srv"]),
      allow_net: Some(svec!["eol.example.com:443"]),
      allow_env: Some(svec!["PORT"]),
      allow_sys: Some(svec!["hostname"]),
      allow_write: Some(vec![]),
      deny_write: Some(svec!["/etc"]),
      ..Default::default()
    };
    let cases = [
      ("ENDE_ALLOW_READ", "/srv/work,/etc", "/etc"),
      ("ENDE_ALLOW_READ", "/", "/"),
      ("ENDE_ALLOW_NET", "eol.example.com", "eol.example.com"),
      ("ENDE_ALLOW_NET", "eol.example.com:80", "eol.example.com:80"),
      ("ENDE_ALLOW_ENV", "HOME", "HOME"),
      ("ENDE_ALLOW_SYS", "osRelease", "osRelease"),
      ("ENDE_ALLOW_WRITE", "/etc/passwd", "/etc/passwd"),
      ("ENDE_ALLOW_FFI", "/lib/foo.so", "/lib/foo.so"),
      ("ENDE_ALLOW_IMPORT", "jsr.io:443", "jsr.io:443"),
    ];
    for (var, value, bad_entry) in cases {
      let mut opts = compiled.clone();
      let err = narrow(&mut opts, &[(var, value)]).unwrap_err();
      assert_eq!(
        err.to_string(),
        format!(
          "{var} entry \"{bad_entry}\" is not granted by the permissions this binary was compiled with"
        )
      );
      assert_eq!(opts, compiled);
    }
  }

  #[test]
  fn narrow_from_env_allow_all_can_be_narrowed() {
    let mut opts = PermissionsOptions {
      allow_read: Some(vec![]),
      allow_net: Some(vec![]),
      allow_run: Some(vec![]),
      allow_sys: Some(vec![]),
      ..Default::default()
    };
    narrow(
      &mut opts,
      &[
        ("ENDE_ALLOW_READ", "/var/lib/app"),
        ("ENDE_ALLOW_NET", "*.example.com,10.0.0.1"),
        ("ENDE_ALLOW_SYS", "hostname"),
      ],
    )
    .unwrap();
    assert_eq!(opts.allow_read, Some(svec!["/var/lib/app"]));
    assert_eq!(opts.allow_net, Some(svec!["*.example.com", "10.0.0.1"]));
    assert_eq!(opts.allow_sys, Some(svec!["hostname"]));
  }

  #[test]
  fn narrow_from_env_expands_bare_net_port() {
    let mut opts = PermissionsOptions {
      allow_net: Some(vec![]),
      ..Default::default()
    };
    narrow(&mut opts, &[("ENDE_ALLOW_NET", ":8080")]).unwrap();
    assert_eq!(
      opts.allow_net,
      Some(svec!["0.0.0.0:8080", "127.0.0.1:8080", "localhost:8080"])
    );
  }

  #[test]
  fn narrow_from_env_rejects_empty_entry() {
    let mut opts = PermissionsOptions {
      allow_env: Some(vec![]),
      ..Default::default()
    };
    let err = narrow(&mut opts, &[("ENDE_ALLOW_ENV", "PORT,")]).unwrap_err();
    assert!(
      matches!(
        err,
        NarrowPermissionsError::InvalidEntry {
          var: "ENDE_ALLOW_ENV",
          ..
        }
      ),
      "{err}"
    );
    assert_eq!(opts.allow_env, Some(vec![]));
  }

  #[test]
  fn narrow_from_env_skips_unresolved_run_entries() {
    // An entry missing from PATH grants nothing, so it can't widen access.
    let mut opts = PermissionsOptions {
      allow_run: Some(svec!["/bin/sh"]),
      ..Default::default()
    };
    narrow(&mut opts, &[("ENDE_ALLOW_RUN", "ende_test_missing_binary")])
      .unwrap();
    assert_eq!(opts.allow_run, Some(svec!["ende_test_missing_binary"]));
  }

  fn intersect(
    granted: PermissionsOptions,
    requested: PermissionsOptions,
  ) -> (PermissionsOptions, Vec<UngrantedPermission>) {
    granted
      .intersect_requested(&requested, &TestPermissionDescriptorParser)
      .unwrap()
  }

  fn ungranted(name: &'static str, entry: Option<&str>) -> UngrantedPermission {
    UngrantedPermission {
      name,
      entry: entry.map(ToString::to_string),
    }
  }

  #[test]
  fn intersect_requested_not_asked_is_not_granted() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_read: Some(vec![]),
        allow_net: Some(svec!["example.com"]),
        prompt: true,
        ..Default::default()
      },
      PermissionsOptions::default(),
    );
    assert_eq!(effective, PermissionsOptions::default());
    assert!(!effective.prompt);
    assert_eq!(missing, vec![]);
  }

  #[test]
  fn intersect_requested_all_and_lists() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        // all ∩ list = list
        allow_read: Some(vec![]),
        // list ∩ all = list
        allow_net: Some(svec!["api.example.com:443"]),
        // all ∩ all = all
        allow_env: Some(vec![]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        allow_net: Some(vec![]),
        allow_env: Some(vec![]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_read, Some(svec!["/data"]));
    assert_eq!(effective.allow_net, Some(svec!["api.example.com:443"]));
    assert_eq!(effective.allow_env, Some(vec![]));
    assert_eq!(missing, vec![]);
  }

  #[test]
  fn intersect_requested_narrower_entry_wins() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_read: Some(svec!["/data/app", "/srv"]),
        allow_net: Some(svec!["api.example.com"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_read: Some(svec!["/data", "/srv/cache"]),
        allow_net: Some(svec!["api.example.com:443"]),
        ..Default::default()
      },
    );
    // The grant narrows /data to /data/app; the manifest narrows /srv to
    // /srv/cache.
    let mut read = effective.allow_read.clone().unwrap();
    read.sort();
    assert_eq!(read, svec!["/data/app", "/srv/cache"]);
    assert_eq!(effective.allow_net, Some(svec!["api.example.com:443"]));
    assert_eq!(missing, vec![]);
  }

  #[test]
  fn intersect_requested_paths_by_component() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_read: Some(svec!["/database"]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_read, None);
    assert_eq!(missing, vec![ungranted("read", Some("/database"))]);
  }

  #[test]
  fn intersect_requested_ungranted_entries_and_kinds() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_net: Some(svec!["api.example.com"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_net: Some(svec!["api.example.com", "other.example.com"]),
        allow_write: Some(vec![]),
        allow_env: Some(svec!["HOME"]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_net, Some(svec!["api.example.com"]));
    assert_eq!(effective.allow_write, None);
    assert_eq!(effective.allow_env, None);
    assert_eq!(
      missing,
      vec![
        ungranted("net", Some("other.example.com")),
        ungranted("write", None),
        ungranted("env", Some("HOME")),
      ]
    );
  }

  #[test]
  fn intersect_requested_keeps_the_grants_denials() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        deny_read: Some(svec!["/data/secret"]),
        ignore_env: Some(svec!["TOKEN"]),
        allow_env: Some(vec![]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        // A manifest's own denials don't count.
        deny_write: Some(svec!["/"]),
        allow_env: Some(vec![]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_read, Some(svec!["/data"]));
    assert_eq!(effective.deny_read, Some(svec!["/data/secret"]));
    assert_eq!(effective.ignore_env, Some(svec!["TOKEN"]));
    assert_eq!(effective.deny_write, None);
    assert_eq!(missing, vec![]);
  }

  #[test]
  fn intersect_requested_env_sys_import_ffi() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_env: Some(svec!["APP_*"]),
        allow_sys: Some(svec!["hostname"]),
        allow_import: Some(svec!["jsr.io"]),
        allow_ffi: Some(svec!["/libs"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_env: Some(svec!["APP_KEY", "HOME"]),
        allow_sys: Some(svec!["hostname", "uid"]),
        allow_import: Some(svec!["jsr.io:443"]),
        allow_ffi: Some(svec!["/libs/a.so"]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_env, Some(svec!["APP_KEY"]));
    assert_eq!(effective.allow_sys, Some(svec!["hostname"]));
    assert_eq!(effective.allow_import, Some(svec!["jsr.io:443"]));
    assert_eq!(effective.allow_ffi, Some(svec!["/libs/a.so"]));
    assert_eq!(
      missing,
      vec![
        ungranted("env", Some("HOME")),
        ungranted("sys", Some("uid"))
      ]
    );
  }

  #[test]
  fn intersect_requested_run_names_match_exactly() {
    // A name that isn't on this host's PATH can't be resolved to compare by
    // path, so it is kept only when the grant names it too.
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_run: Some(svec!["ende_test_missing_binary"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_run: Some(svec![
          "ende_test_missing_binary",
          "ende_test_other_missing_binary"
        ]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_run, Some(svec!["ende_test_missing_binary"]));
    assert_eq!(
      missing,
      vec![ungranted("run", Some("ende_test_other_missing_binary"))]
    );
  }

  #[test]
  fn intersect_requested_expands_bare_net_ports() {
    let (effective, missing) = intersect(
      PermissionsOptions {
        allow_net: Some(svec!["localhost:8080"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_net: Some(svec![":8080"]),
        ..Default::default()
      },
    );
    assert_eq!(effective.allow_net, Some(svec!["localhost:8080"]));
    assert_eq!(
      missing,
      vec![
        ungranted("net", Some("0.0.0.0:8080")),
        ungranted("net", Some("127.0.0.1:8080")),
      ]
    );
  }

  #[test]
  fn intersect_requested_result_builds() {
    let (effective, _) = intersect(
      PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        deny_read: Some(svec!["/data/secret"]),
        allow_net: Some(vec![]),
        allow_run: Some(svec!["ende_test_missing_binary"]),
        ..Default::default()
      },
      PermissionsOptions {
        allow_read: Some(vec![]),
        allow_net: Some(svec!["example.com:443"]),
        allow_run: Some(vec![]),
        ..Default::default()
      },
    );
    Permissions::from_options(&TestPermissionDescriptorParser, &effective)
      .unwrap();
  }

  #[test]
  fn intersect_requested_invalid_entry() {
    let err = PermissionsOptions {
      allow_net: Some(vec![]),
      ..Default::default()
    }
    .intersect_requested(
      &PermissionsOptions {
        allow_net: Some(svec!["exa mple.com"]),
        ..Default::default()
      },
      &TestPermissionDescriptorParser,
    );
    // All ∩ list keeps the list unparsed; from_options reports it later.
    // A list ∩ list has to parse it now.
    assert!(err.is_ok());
    let err = PermissionsOptions {
      allow_net: Some(svec!["example.com"]),
      ..Default::default()
    }
    .intersect_requested(
      &PermissionsOptions {
        allow_net: Some(svec!["exa mple.com"]),
        ..Default::default()
      },
      &TestPermissionDescriptorParser,
    )
    .unwrap_err();
    assert!(
      err
        .to_string()
        .starts_with("net entry \"exa mple.com\" is invalid"),
      "{err}"
    );
  }

  #[test]
  fn deep_clone_without_prompt_preserves_state_without_prompting() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/allowed"]),
        deny_read: Some(svec!["/denied"]),
        prompt: true,
        ..Default::default()
      },
    )
    .unwrap();
    let permissions = PermissionsContainer::new(Arc::new(parser), permissions);
    let snapshot = permissions.deep_clone_without_prompt();

    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    prompt_value.set(true);

    assert!(
      snapshot
        .check_open(
          Cow::Borrowed(Path::new("/unresolved")),
          OpenAccessKind::Read,
          None,
        )
        .is_err()
    );
    assert!(
      snapshot
        .check_open(
          Cow::Borrowed(Path::new("/allowed/file")),
          OpenAccessKind::Read,
          None,
        )
        .is_ok()
    );
    assert!(
      snapshot
        .check_open(
          Cow::Borrowed(Path::new("/denied/file")),
          OpenAccessKind::Read,
          None,
        )
        .is_err()
    );

    assert_eq!(
      permissions.query_read(Some("/unresolved")).unwrap(),
      PermissionState::Prompt
    );
    assert!(
      permissions
        .check_open(
          Cow::Borrowed(Path::new("/unresolved")),
          OpenAccessKind::Read,
          None,
        )
        .is_ok()
    );
    assert_eq!(
      snapshot.query_read(Some("/unresolved")).unwrap(),
      PermissionState::Prompt
    );
  }

  #[test]
  fn check_paths() {
    set_prompter(Box::new(TestPrompter));
    let allowlist = svec!["/a/specific/dir/name", "/a/specific", "/b/c"];

    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(allowlist.clone()),
        allow_write: Some(allowlist.clone()),
        allow_ffi: Some(allowlist),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    let cases = [
      // Inside of /a/specific and /a/specific/dir/name
      ("/a/specific/dir/name", true),
      // Inside of /a/specific but outside of /a/specific/dir/name
      ("/a/specific/dir", true),
      // Inside of /a/specific and /a/specific/dir/name
      ("/a/specific/dir/name/inner", true),
      // Inside of /a/specific but outside of /a/specific/dir/name
      ("/a/specific/other/dir", true),
      // Exact match with /b/c
      ("/b/c", true),
      // Sub path within /b/c
      ("/b/c/sub/path", true),
      // Sub path within /b/c, needs normalizing
      ("/b/c/sub/path/../path/.", true),
      // Inside of /b but outside of /b/c
      ("/b/e", false),
      // Inside of /a but outside of /a/specific
      ("/a/b", false),
    ];

    for (path, is_ok) in cases {
      assert_eq!(
        perms
          .check_open(
            Cow::Borrowed(Path::new(path)),
            OpenAccessKind::Read,
            Some("api")
          )
          .is_ok(),
        is_ok
      );
      assert_eq!(
        perms
          .check_open(
            Cow::Borrowed(Path::new(path)),
            OpenAccessKind::Write,
            Some("api")
          )
          .is_ok(),
        is_ok
      );
      assert_eq!(
        perms.check_ffi(Cow::Borrowed(Path::new(path))).is_ok(),
        is_ok
      );
    }
  }

  #[test]
  #[cfg(target_os = "macos")]
  fn check_paths_macos_unicode_normalization() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;

    // Deny a path containing ß — on APFS this is the same file as one with "ss"
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        deny_read: Some(svec!["/data/file_\u{00df}.txt"]),
        allow_write: Some(svec!["/data"]),
        deny_write: Some(svec!["/data/file_\u{00df}.txt"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Access via "ss" form must also be denied (APFS treats ß and ss as same file)
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/data/file_ss.txt")),
          OpenAccessKind::Read,
          Some("api")
        )
        .is_err(),
      "deny-read bypass via ß/ss equivalence"
    );
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/data/file_ss.txt")),
          OpenAccessKind::Write,
          Some("api")
        )
        .is_err(),
      "deny-write bypass via ß/ss equivalence"
    );

    // NFC é (U+00E9) vs NFD e + combining accent (U+0065 U+0301)
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        deny_read: Some(svec!["/data/file_\u{00e9}.txt"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/data/file_e\u{0301}.txt")),
          OpenAccessKind::Read,
          Some("api")
        )
        .is_err(),
      "deny-read bypass via NFC/NFD equivalence"
    );

    // Case insensitivity: APFS is case-insensitive by default
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        deny_read: Some(svec!["/data/SECRET.txt"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/data/secret.txt")),
          OpenAccessKind::Read,
          Some("api")
        )
        .is_err(),
      "deny-read bypass via case insensitivity"
    );

    // fi ligature (U+FB01) vs "fi" — NFKD compatibility decomposition
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        deny_read: Some(svec!["/data/file_\u{fb01}.txt"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/data/file_fi.txt")),
          OpenAccessKind::Read,
          Some("api")
        )
        .is_err(),
      "deny-read bypass via fi ligature equivalence"
    );
  }

  #[test]
  fn test_check_net_with_values() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec![
          "localhost",
          "deno.land",
          "github.com:3000",
          "127.0.0.1",
          "172.16.0.2:8000",
          "www.github.com:443",
          "80.example.com:80",
          "443.example.com:443",
          "*.discord.gg"
        ]),
        ..Default::default()
      },
    )
    .unwrap();

    let domain_tests = vec![
      ("localhost", 1234, true),
      ("deno.land", 0, true),
      ("deno.land", 3000, true),
      ("deno.lands", 0, false),
      ("deno.lands", 3000, false),
      ("github.com", 3000, true),
      ("github.com", 0, false),
      ("github.com", 2000, false),
      ("github.net", 3000, false),
      ("127.0.0.1", 0, true),
      ("127.0.0.1", 3000, true),
      ("127.0.0.2", 0, false),
      ("127.0.0.2", 3000, false),
      ("172.16.0.2", 8000, true),
      ("172.16.0.2", 0, false),
      ("172.16.0.2", 6000, false),
      ("172.16.0.1", 8000, false),
      ("443.example.com", 444, false),
      ("80.example.com", 81, false),
      ("80.example.com", 80, true),
      ("discord.gg", 0, true),
      ("foo.discord.gg", 0, true),
      // Just some random hosts that should err
      ("somedomain", 0, false),
      ("192.168.0.1", 0, false),
    ];

    for (host, port, is_ok) in domain_tests {
      let host = Host::parse_for_query(host).unwrap();
      let descriptor = NetDescriptor(host, Some(port));
      assert_eq!(
        is_ok,
        perms.net.check(&descriptor, None).is_ok(),
        "{descriptor}",
      );
    }
  }

  #[test]
  fn test_check_net_only_flag() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec![]), // this means `--allow-net` is present without values following `=` sign
        ..Default::default()
      },
    )
    .unwrap();

    let domain_tests = vec![
      ("localhost", 1234),
      ("deno.land", 0),
      ("deno.land", 3000),
      ("deno.lands", 0),
      ("deno.lands", 3000),
      ("github.com", 3000),
      ("github.com", 0),
      ("github.com", 2000),
      ("github.net", 3000),
      ("127.0.0.1", 0),
      ("127.0.0.1", 3000),
      ("127.0.0.2", 0),
      ("127.0.0.2", 3000),
      ("172.16.0.2", 8000),
      ("172.16.0.2", 0),
      ("172.16.0.2", 6000),
      ("172.16.0.1", 8000),
      ("somedomain", 0),
      ("192.168.0.1", 0),
    ];

    for (host_str, port) in domain_tests {
      let host = Host::parse_for_query(host_str).unwrap();
      let descriptor = NetDescriptor(host, Some(port));
      assert!(
        perms.net.check(&descriptor, None).is_ok(),
        "expected {host_str}:{port} to pass"
      );
    }
  }

  #[test]
  fn test_check_net_no_flag() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: None,
        ..Default::default()
      },
    )
    .unwrap();

    let domain_tests = vec![
      ("localhost", 1234),
      ("deno.land", 0),
      ("deno.land", 3000),
      ("deno.lands", 0),
      ("deno.lands", 3000),
      ("github.com", 3000),
      ("github.com", 0),
      ("github.com", 2000),
      ("github.net", 3000),
      ("127.0.0.1", 0),
      ("127.0.0.1", 3000),
      ("127.0.0.2", 0),
      ("127.0.0.2", 3000),
      ("172.16.0.2", 8000),
      ("172.16.0.2", 0),
      ("172.16.0.2", 6000),
      ("172.16.0.1", 8000),
      ("somedomain", 0),
      ("192.168.0.1", 0),
    ];

    for (host_str, port) in domain_tests {
      let host = Host::parse_for_query(host_str).unwrap();
      let descriptor = NetDescriptor(host, Some(port));
      assert!(
        perms.net.check(&descriptor, None).is_err(),
        "expected {host_str}:{port} to fail"
      );
    }
  }

  #[test]
  fn test_check_net_deny_resolved_ip() {
    // Regression test: deny rules written as IP literals must also block
    // connections after DNS resolution, preventing bypasses via numeric
    // hostname aliases (e.g. 2130706433 → 127.0.0.1).
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec![]),
        deny_net: Some(svec!["127.0.0.1"]),
        ..Default::default()
      },
    )
    .unwrap();

    // The resolved IP 127.0.0.1 should be denied regardless of original
    // hostname.
    let denied_ip = std::net::IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
    let desc = NetDescriptor(Host::Ip(denied_ip), Some(12345));
    assert!(
      perms.net.check_resolved_ip_deny(&desc).is_err(),
      "resolved 127.0.0.1 should be denied"
    );

    // A different IP should not be denied.
    let allowed_ip = std::net::IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1));
    let desc = NetDescriptor(Host::Ip(allowed_ip), Some(12345));
    assert!(
      perms.net.check_resolved_ip_deny(&desc).is_ok(),
      "resolved 192.168.1.1 should not be denied"
    );
  }

  #[test]
  fn test_check_net_resolved_ipv4_mapped_ipv6() {
    for deny_rule in ["127.0.0.1", "127.0.0.0/8", "127.0.0.1:8080"] {
      let parser = TestPermissionDescriptorParser;
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_net: Some(svec!["example.com"]),
          deny_net: Some(vec![deny_rule.to_string()]),
          prompt: false,
          ..Default::default()
        },
      )
      .unwrap();
      let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

      // The hostname is allowed before DNS resolution.
      assert!(perms.check_net(&("example.com", Some(8080)), "api").is_ok());
      for ip in ["127.0.0.1", "::ffff:127.0.0.1"] {
        assert!(
          perms
            .check_net_resolved(&ip.parse().unwrap(), 8080, "api")
            .is_err(),
          "resolved {ip}:8080 should be denied by {deny_rule}"
        );
      }

      // Unrelated addresses remain allowed by the post-resolution check.
      for ip in ["192.168.1.1", "::ffff:192.168.1.1", "::1"] {
        assert!(
          perms
            .check_net_resolved(&ip.parse().unwrap(), 8080, "api")
            .is_ok(),
          "resolved {ip}:8080 should not be denied by {deny_rule}"
        );
      }
      if deny_rule == "127.0.0.1:8080" {
        assert!(
          perms
            .check_net_resolved(
              &"::ffff:127.0.0.1".parse().unwrap(),
              9090,
              "api"
            )
            .is_ok()
        );
      }
    }
  }

  #[test]
  fn test_check_net_deny_resolved_ip_subnet() {
    // Regression test: subnet-based deny rules (e.g. --deny-net=127.0.0.0/8)
    // must also block resolved IPs that fall within the subnet, preventing
    // bypasses via numeric hostname aliases (e.g. 2130706433 → 127.0.0.1).
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec![]),
        deny_net: Some(svec!["127.0.0.0/8"]),
        ..Default::default()
      },
    )
    .unwrap();

    // 127.0.0.1 falls within the 127.0.0.0/8 subnet — should be denied.
    let denied_ip = std::net::IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1));
    let desc = NetDescriptor(Host::Ip(denied_ip), Some(8000));
    assert!(
      perms.net.check_resolved_ip_deny(&desc).is_err(),
      "resolved 127.0.0.1 should be denied by 127.0.0.0/8 subnet rule"
    );

    // 127.1.2.3 also falls within 127.0.0.0/8 — should be denied.
    let denied_ip2 = std::net::IpAddr::V4(Ipv4Addr::new(127, 1, 2, 3));
    let desc = NetDescriptor(Host::Ip(denied_ip2), Some(9000));
    assert!(
      perms.net.check_resolved_ip_deny(&desc).is_err(),
      "resolved 127.1.2.3 should be denied by 127.0.0.0/8 subnet rule"
    );

    // 192.168.1.1 is outside the subnet — should not be denied.
    let allowed_ip = std::net::IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1));
    let desc = NetDescriptor(Host::Ip(allowed_ip), Some(8000));
    assert!(
      perms.net.check_resolved_ip_deny(&desc).is_ok(),
      "resolved 192.168.1.1 should not be denied by 127.0.0.0/8 subnet rule"
    );
  }

  #[test]
  fn test_check_net_url() {
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec![
          "localhost",
          "deno.land",
          "github.com:3000",
          "127.0.0.1",
          "172.16.0.2:8000",
          "www.github.com:443"
        ]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    let url_tests = vec![
      // Any protocol + port for localhost should be ok, since we don't specify
      ("http://localhost", true),
      ("https://localhost", true),
      ("https://localhost:4443", true),
      ("tcp://localhost:5000", true),
      ("udp://localhost:6000", true),
      // Correct domain + any port and protocol should be ok incorrect shouldn't
      ("https://deno.land/std/example/welcome.ts", true),
      ("https://deno.land:3000/std/example/welcome.ts", true),
      ("https://deno.lands/std/example/welcome.ts", false),
      ("https://deno.lands:3000/std/example/welcome.ts", false),
      // Correct domain + port should be ok all other combinations should err
      ("https://github.com:3000/denoland/deno", true),
      ("https://github.com/denoland/deno", false),
      ("https://github.com:2000/denoland/deno", false),
      ("https://github.net:3000/denoland/deno", false),
      // Correct ipv4 address + any port should be ok others should err
      ("tcp://127.0.0.1", true),
      ("https://127.0.0.1", true),
      ("tcp://127.0.0.1:3000", true),
      ("https://127.0.0.1:3000", true),
      ("tcp://127.0.0.2", false),
      ("https://127.0.0.2", false),
      ("tcp://127.0.0.2:3000", false),
      ("https://127.0.0.2:3000", false),
      // Correct address + port should be ok all other combinations should err
      ("tcp://172.16.0.2:8000", true),
      ("https://172.16.0.2:8000", true),
      ("tcp://172.16.0.2", false),
      ("https://172.16.0.2", false),
      ("tcp://172.16.0.2:6000", false),
      ("https://172.16.0.2:6000", false),
      ("tcp://172.16.0.1:8000", false),
      ("https://172.16.0.1:8000", false),
      // Testing issue #6531 (Network permissions check doesn't account for well-known default ports) so we dont regress
      ("https://www.github.com:443/robots.txt", true),
    ];

    for (url_str, is_ok) in url_tests {
      let u = Url::parse(url_str).unwrap();
      assert_eq!(is_ok, perms.check_net_url(&u, "api()").is_ok(), "{}", u);
    }
  }

  #[test]
  fn check_specifiers() {
    set_prompter(Box::new(TestPrompter));
    let read_allowlist = if cfg!(target_os = "windows") {
      svec!["C:\\a"]
    } else {
      svec!["/a"]
    };
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(read_allowlist),
        allow_import: Some(svec!["localhost"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    let mut fixtures = vec![
      (
        Url::parse("http://localhost:4545/mod.ts").unwrap(),
        CheckSpecifierKind::Static,
        true,
      ),
      (
        Url::parse("http://localhost:4545/mod.ts").unwrap(),
        CheckSpecifierKind::Dynamic,
        true,
      ),
      (
        Url::parse("http://deno.land/x/mod.ts").unwrap(),
        CheckSpecifierKind::Dynamic,
        false,
      ),
      (
        Url::parse("data:text/plain,Hello%2C%20Deno!").unwrap(),
        CheckSpecifierKind::Dynamic,
        true,
      ),
    ];

    if cfg!(target_os = "windows") {
      fixtures.push((
        Url::parse("file:///C:/a/mod.ts").unwrap(),
        CheckSpecifierKind::Dynamic,
        true,
      ));
      fixtures.push((
        Url::parse("file:///C:/b/mod.ts").unwrap(),
        CheckSpecifierKind::Static,
        true,
      ));
      fixtures.push((
        Url::parse("file:///C:/b/mod.ts").unwrap(),
        CheckSpecifierKind::Dynamic,
        false,
      ));
    } else {
      fixtures.push((
        Url::parse("file:///a/mod.ts").unwrap(),
        CheckSpecifierKind::Dynamic,
        true,
      ));
      fixtures.push((
        Url::parse("file:///b/mod.ts").unwrap(),
        CheckSpecifierKind::Static,
        true,
      ));
      fixtures.push((
        Url::parse("file:///b/mod.ts").unwrap(),
        CheckSpecifierKind::Dynamic,
        false,
      ));
    }

    for (specifier, kind, expected) in fixtures {
      assert_eq!(
        perms.check_specifier(&specifier, kind).is_ok(),
        expected,
        "{}",
        specifier,
      );
    }
  }

  // A static import needs no grant, but a rule naming its path refuses it.
  #[test]
  fn check_specifier_static_honours_path_rules() {
    set_prompter(Box::new(TestPrompter));
    let (denied, ignored, other) = if cfg!(windows) {
      (
        "file:///C:/b/mod.ts",
        "file:///C:/i/mod.ts",
        "file:///C:/c/mod.ts",
      )
    } else {
      ("file:///b/mod.ts", "file:///i/mod.ts", "file:///c/mod.ts")
    };
    let container = |options: PermissionsOptions| {
      let parser = TestPermissionDescriptorParser;
      let perms = Permissions::from_options(&parser, &options).unwrap();
      PermissionsContainer::new(Arc::new(parser), perms)
    };
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    let perms = container(PermissionsOptions {
      deny_read: Some(svec![format!("{root}b")]),
      ignore_read: Some(svec![format!("{root}i")]),
      ..Default::default()
    });
    let check = |perms: &PermissionsContainer, url: &str| {
      perms
        .check_specifier(&Url::parse(url).unwrap(), CheckSpecifierKind::Static)
    };
    assert!(matches!(
      check(&perms, denied),
      Err(PermissionCheckError::PermissionDenied(_))
    ));
    assert_eq!(
      check(&perms, ignored).unwrap_err().kind(),
      std::io::ErrorKind::NotFound
    );
    assert!(check(&perms, other).is_ok());
    // An allow rule doesn't widen a deny rule inside it.
    let perms = container(PermissionsOptions {
      allow_read: Some(svec![root]),
      deny_read: Some(svec![format!("{root}b")]),
      ..Default::default()
    });
    assert!(check(&perms, denied).is_err());
    // An import from outside the project: a deny rule's denial keeps its
    // own wording; a missing grant's is replaced.
    let outside = |perms: &PermissionsContainer, url: &str| {
      perms
        .check_import_outside_project(&Url::parse(url).unwrap(), || {
          "why".to_string()
        })
        .unwrap_err()
        .to_string()
    };
    assert_ne!(outside(&perms, denied), "why");
    assert_eq!(outside(&container(Default::default()), other), "why");
    // A bare `--deny-read` names no path: code still loads.
    let perms = container(PermissionsOptions {
      deny_read: Some(vec![]),
      ..Default::default()
    });
    assert!(check(&perms, other).is_ok());
    assert!(
      perms
        .check_specifier(
          &Url::parse(other).unwrap(),
          CheckSpecifierKind::Dynamic
        )
        .is_err()
    );
  }

  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn project_folder() {
    let dir = std::env::temp_dir()
      .join(format!("ende-project-folder-{}", std::process::id()));
    let home = dir.join("home");
    let project = home.join("app");
    std::fs::create_dir_all(project.join("sub")).unwrap();
    std::fs::write(project.join("data.txt"), "data").unwrap();
    std::fs::write(dir.join("secret.txt"), "secret").unwrap();

    let none = ProjectFolder::new(Path::new("/"), None);
    assert!(none.path().is_none());
    assert!(!none.contains(&project.join("data.txt")));
    assert!(ProjectFolder::new(&home, Some(&home)).path().is_none());
    assert!(ProjectFolder::new(&dir, Some(&home)).path().is_none());
    let folder = ProjectFolder::new(&project, Some(&home));
    assert_eq!(folder.path(), Some(project.as_path()));
    assert!(folder.contains(&project.join("data.txt")));
    assert!(folder.contains(&project.join("sub").join("missing.txt")));
    assert!(!folder.contains(&dir.join("secret.txt")));
    assert!(
      !folder.contains(&project.join("..").join("..").join("secret.txt"))
    );
    // A sibling whose name starts with the folder's isn't in it.
    assert!(!folder.contains(&home.join("app2").join("x.txt")));
    let message =
      folder.outside_message(&dir.join("secret.txt"), "is imported");
    assert!(
      message.contains(&format!(
        "which is imported from outside the project folder \"{}\"",
        project.display()
      )),
      "{message}"
    );
    assert!(
      none
        .outside_message(&dir.join("secret.txt"), "is imported")
        .contains("while there is no project folder"),
    );
    // No hint to put an ende.json where it can't count: the folders' only
    // common ancestor holds the home folder.
    assert!(!message.contains("put an ende.json"), "{message}");
    let nested = ProjectFolder::new(&project.join("sub"), Some(&home));
    assert!(
      nested
        .outside_message(&project.join("data.txt"), "is imported")
        .contains("or put an ende.json in a folder that holds both")
    );
    let message = folder
      .clone()
      .for_lint_plugins()
      .outside_message(&dir.join("secret.txt"), "is imported");
    assert!(
      message.contains("lint plugins have no read access"),
      "{message}"
    );
    assert!(!message.contains("--allow-read"), "{message}");
    let lint = folder.clone().for_lint_plugins();
    assert!(
      folder
        .lint_plugin_code_error(&dir.join("secret.txt"))
        .is_none()
    );
    assert!(
      lint
        .lint_plugin_code_error(&dir.join("secret.txt"))
        .is_some()
    );
    assert!(
      lint
        .lint_plugin_code_error(&project.join("config"))
        .is_some()
    );
    assert!(
      lint
        .lint_plugin_code_error(&project.join("a.cjs"))
        .is_some()
    );
    assert!(
      lint
        .lint_plugin_code_error(&project.join("a.d.ts"))
        .is_none()
    );
    assert!(
      lint
        .lint_plugin_code_error(&project.join("a.MJS"))
        .is_none()
    );
    #[cfg(unix)]
    {
      std::os::unix::fs::symlink(
        dir.join("secret.txt"),
        project.join("link.txt"),
      )
      .unwrap();
      assert!(!folder.contains(&project.join("link.txt")));
    }
    #[cfg(target_os = "macos")]
    assert!(folder.contains(
      &PathBuf::from(project.to_string_lossy().to_uppercase()).join("DATA.TXT")
    ));
    std::fs::remove_dir_all(&dir).unwrap();
  }

  // `localhost` matches no deny rule as written, so a specifier check that
  // stopped at the hostname would let it through — including for a module
  // already in the cache, which never reaches the connector's own check.
  #[test]
  fn check_specifier_resolved_ip_deny() {
    set_prompter(Box::new(TestPrompter));
    let container = |deny_import: Vec<String>| {
      let parser = TestPermissionDescriptorParser;
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_import: Some(vec![]),
          deny_import: Some(deny_import),
          ..Default::default()
        },
      )
      .unwrap();
      PermissionsContainer::new(Arc::new(parser), perms)
    };
    let specifier = Url::parse("http://localhost:4545/mod.ts").unwrap();
    let check = |perms: PermissionsContainer| {
      perms
        .check_specifier(&specifier, CheckSpecifierKind::Static)
        .is_ok()
    };

    assert!(!check(container(svec!["127.0.0.1", "[::1]"])));
    // a subnet covering the resolved address denies it just the same
    assert!(!check(container(svec!["127.0.0.0/8", "[::1]"])));
    // a deny rule for an address `localhost` does not resolve to
    assert!(check(container(svec!["192.0.2.1"])));
    // no IP-literal rule at all, so nothing is resolved
    assert!(check(container(svec!["example.com"])));
  }

  #[test]
  fn test_query() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let perms1 = Permissions::allow_all();
    let perms2 = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo"]),
        allow_write: Some(svec!["/foo"]),
        allow_ffi: Some(svec!["/foo"]),
        allow_net: Some(svec!["127.0.0.1:8000"]),
        allow_env: Some(svec!["HOME"]),
        allow_sys: Some(svec!["hostname"]),
        allow_run: Some(svec!["/deno"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms3 = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        deny_read: Some(svec!["/foo"]),
        deny_write: Some(svec!["/foo"]),
        deny_ffi: Some(svec!["/foo"]),
        deny_net: Some(svec!["127.0.0.1:8000"]),
        deny_env: Some(svec!["HOME"]),
        deny_sys: Some(svec!["hostname"]),
        deny_run: Some(svec!["deno"]),
        deny_import: Some(svec!["example.com:443"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms4 = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec!["/foo"]),
        allow_write: Some(vec![]),
        deny_write: Some(svec!["/foo"]),
        allow_ffi: Some(vec![]),
        deny_ffi: Some(svec!["/foo"]),
        allow_net: Some(vec![]),
        deny_net: Some(svec!["127.0.0.1:8000"]),
        allow_env: Some(vec![]),
        deny_env: Some(svec!["HOME"]),
        allow_sys: Some(vec![]),
        deny_sys: Some(svec!["hostname"]),
        allow_run: Some(vec![]),
        deny_run: Some(svec!["deno"]),
        allow_import: Some(vec![]),
        deny_import: Some(svec!["example.com:443"]),
        ..Default::default()
      },
    )
    .unwrap();
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };
    let write_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_write()
    };
    let ffi_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_ffi()
    };
    #[rustfmt::skip]
    {
      assert_eq!(perms1.read.query(None), PermissionState::Granted);
      assert_eq!(perms1.read.query(Some(&read_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms2.read.query(None), PermissionState::Prompt);
      assert_eq!(perms2.read.query(Some(&read_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms2.read.query(Some(&read_query("/foo/bar"))), PermissionState::Granted);
      assert_eq!(perms3.read.query(None), PermissionState::Prompt);
      assert_eq!(perms3.read.query(Some(&read_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms3.read.query(Some(&read_query("/foo/bar"))), PermissionState::Denied);
      assert_eq!(perms4.read.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.read.query(Some(&read_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms4.read.query(Some(&read_query("/foo/bar"))), PermissionState::Denied);
      assert_eq!(perms4.read.query(Some(&read_query("/bar"))), PermissionState::Granted);
      assert_eq!(perms1.write.query(None), PermissionState::Granted);
      assert_eq!(perms1.write.query(Some(&write_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms2.write.query(None), PermissionState::Prompt);
      assert_eq!(perms2.write.query(Some(&write_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms2.write.query(Some(&write_query("/foo/bar"))), PermissionState::Granted);
      assert_eq!(perms3.write.query(None), PermissionState::Prompt);
      assert_eq!(perms3.write.query(Some(&write_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms3.write.query(Some(&write_query("/foo/bar"))), PermissionState::Denied);
      assert_eq!(perms4.write.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.write.query(Some(&write_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms4.write.query(Some(&write_query("/foo/bar"))), PermissionState::Denied);
      assert_eq!(perms4.write.query(Some(&write_query("/bar"))), PermissionState::Granted);
      assert_eq!(perms1.ffi.query(None), PermissionState::Granted);
      assert_eq!(perms1.ffi.query(Some(&ffi_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms2.ffi.query(None), PermissionState::Prompt);
      assert_eq!(perms2.ffi.query(Some(&ffi_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms2.ffi.query(Some(&ffi_query("/foo/bar"))), PermissionState::Granted);
      assert_eq!(perms3.ffi.query(None), PermissionState::Prompt);
      assert_eq!(perms3.ffi.query(Some(&ffi_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms3.ffi.query(Some(&ffi_query("/foo/bar"))), PermissionState::Denied);
      assert_eq!(perms4.ffi.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.ffi.query(Some(&ffi_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms4.ffi.query(Some(&ffi_query("/foo/bar"))), PermissionState::Denied);
      assert_eq!(perms4.ffi.query(Some(&ffi_query("/bar"))), PermissionState::Granted);
      assert_eq!(perms1.net.query(None), PermissionState::Granted);
      assert_eq!(perms1.net.query(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), None))), PermissionState::Granted);
      assert_eq!(perms2.net.query(None), PermissionState::Prompt);
      assert_eq!(perms2.net.query(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)))), PermissionState::Granted);
      assert_eq!(perms3.net.query(None), PermissionState::Prompt);
      assert_eq!(perms3.net.query(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)))), PermissionState::Denied);
      assert_eq!(perms4.net.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.net.query(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)))), PermissionState::Denied);
      assert_eq!(perms4.net.query(Some(&NetDescriptor(Host::must_parse("192.168.0.1"), Some(8000)))), PermissionState::Granted);
      assert_eq!(perms1.env.query(None), PermissionState::Granted);
      assert_eq!(perms1.env.query(Some("HOME")), PermissionState::Granted);
      assert_eq!(perms2.env.query(None), PermissionState::Prompt);
      assert_eq!(perms2.env.query(Some("HOME")), PermissionState::Granted);
      assert_eq!(perms3.env.query(None), PermissionState::Prompt);
      assert_eq!(perms3.env.query(Some("HOME")), PermissionState::Denied);
      assert_eq!(perms4.env.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.env.query(Some("HOME")), PermissionState::Denied);
      assert_eq!(perms4.env.query(Some("AWAY")), PermissionState::Granted);
      let sys_desc = |name: &str| SysDescriptor::parse(name.to_string()).unwrap();
      assert_eq!(perms1.sys.query(None), PermissionState::Granted);
      assert_eq!(perms1.sys.query(Some(&sys_desc("osRelease"))), PermissionState::Granted);
      assert_eq!(perms2.sys.query(None), PermissionState::Prompt);
      assert_eq!(perms2.sys.query(Some(&sys_desc("hostname"))), PermissionState::Granted);
      assert_eq!(perms3.sys.query(None), PermissionState::Prompt);
      assert_eq!(perms3.sys.query(Some(&sys_desc("hostname"))), PermissionState::Denied);
      assert_eq!(perms4.sys.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.sys.query(Some(&sys_desc("hostname"))), PermissionState::Denied);
      assert_eq!(perms4.sys.query(Some(&sys_desc("uid"))), PermissionState::Granted);
      assert_eq!(perms1.run.query(None), PermissionState::Granted);
      let ende_run_query = RunQueryDescriptor::Path(PathQueryDescriptor::new_known_absolute(Cow::Owned(PathBuf::from("/deno"))).with_requested("deno".to_string()));
      let node_run_query = RunQueryDescriptor::Path(
        PathQueryDescriptor::new_known_absolute(Cow::Owned(PathBuf::from("/node"))).with_requested("node".to_string())
      );
      assert_eq!(perms1.run.query(Some(&ende_run_query)), PermissionState::Granted);
      assert_eq!(perms1.write.query(Some(&write_query("/deno"))), PermissionState::Granted);
      assert_eq!(perms2.run.query(None), PermissionState::Prompt);
      assert_eq!(perms2.run.query(Some(&ende_run_query)), PermissionState::Granted);
      assert_eq!(perms2.write.query(Some(&write_query("/deno"))), PermissionState::Denied);
      assert_eq!(perms3.run.query(None), PermissionState::Prompt);
      assert_eq!(perms3.run.query(Some(&ende_run_query)), PermissionState::Denied);
      assert_eq!(perms4.run.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.run.query(Some(&ende_run_query)), PermissionState::Denied);
      assert_eq!(perms4.run.query(Some(&node_run_query)), PermissionState::Granted);
      assert_eq!(perms3.import.query(None), PermissionState::Prompt);
      assert_eq!(perms3.import.query(Some(&ImportDescriptor(NetDescriptor(Host::must_parse("example.com"), Some(443))))), PermissionState::Denied);
      assert_eq!(perms4.import.query(None), PermissionState::GrantedPartial);
      assert_eq!(perms4.import.query(Some(&ImportDescriptor(NetDescriptor(Host::must_parse("example.com"), Some(443))))), PermissionState::Denied);
      assert_eq!(perms4.import.query(Some(&ImportDescriptor(NetDescriptor(Host::must_parse("deno.land"), Some(443))))), PermissionState::Granted);
    };
    #[rustfmt::skip]
    {
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_read: Some(svec!["/foo/specific"]),
          deny_read: Some(svec!["/foo"]),
          allow_write: Some(svec!["/foo/specific"]),
          deny_write: Some(svec!["/foo"]),
          allow_ffi: Some(svec!["/foo/specific"]),
          deny_ffi: Some(svec!["/foo"]),
          ..Default::default()
        },
      )
      .unwrap();
      assert_eq!(perms.read.query(Some(&read_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms.read.query(Some(&read_query("/"))), PermissionState::Prompt);
      assert_eq!(perms.read.query(Some(&read_query("/foo/specific"))), PermissionState::Granted);
      assert_eq!(perms.read.query(Some(&read_query("/foo/specific/data.txt"))), PermissionState::Granted);
      assert_eq!(perms.write.query(Some(&write_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms.write.query(Some(&write_query("/foo/specific"))), PermissionState::Granted);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo/specific"))), PermissionState::Granted);
    };
    #[rustfmt::skip]
    {
      // flipped above
      let perms = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_read: Some(svec!["/foo"]),
          deny_read: Some(svec!["/foo/specific"]),
          allow_write: Some(svec!["/foo"]),
          deny_write: Some(svec!["/foo/specific"]),
          allow_ffi: Some(svec!["/foo"]),
          deny_ffi: Some(svec!["/foo/specific"]),
          ..Default::default()
        },
      )
      .unwrap();
      assert_eq!(perms.read.query(Some(&read_query("/foo"))), PermissionState::GrantedPartial);
      assert_eq!(perms.read.query(Some(&read_query("/foo/bar"))), PermissionState::Granted);
      assert_eq!(perms.read.query(Some(&read_query("/"))), PermissionState::Prompt);
      assert_eq!(perms.read.query(Some(&read_query("/foo/specific"))), PermissionState::Denied);
      assert_eq!(perms.read.query(Some(&read_query("/foo/specific/data.txt"))), PermissionState::Denied);
      assert_eq!(perms.write.query(Some(&write_query("/foo"))), PermissionState::GrantedPartial);
      assert_eq!(perms.write.query(Some(&write_query("/foo/bar"))), PermissionState::Granted);
      assert_eq!(perms.write.query(Some(&write_query("/foo/specific"))), PermissionState::Denied);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo"))), PermissionState::GrantedPartial);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo/bar"))), PermissionState::Granted);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo/specific"))), PermissionState::Denied);
    };
  }

  #[test]
  fn test_request() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms: Permissions = Permissions::none_with_prompt();
    let mut perms_no_prompt: Permissions = Permissions::none_without_prompt();
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };
    let write_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_write()
    };
    let ffi_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_ffi()
    };
    #[rustfmt::skip]
    {
      let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
      prompt_value.set(true);
      assert_eq!(perms.read.request(Some(&read_query("/foo"))), PermissionState::Granted);
      assert_eq!(perms.read.query(None), PermissionState::Prompt);
      prompt_value.set(false);
      assert_eq!(perms.read.request(Some(&read_query("/foo/bar"))), PermissionState::Granted);
      prompt_value.set(false);
      assert_eq!(perms.write.request(Some(&write_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms.write.query(Some(&write_query("/foo/bar"))), PermissionState::Prompt);
      prompt_value.set(true);
      assert_eq!(perms.write.request(None), PermissionState::Denied);
      prompt_value.set(false);
      assert_eq!(perms.ffi.request(Some(&ffi_query("/foo"))), PermissionState::Denied);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo/bar"))), PermissionState::Prompt);
      prompt_value.set(true);
      assert_eq!(perms.ffi.request(None), PermissionState::Denied);
      prompt_value.set(true);
      assert_eq!(perms.net.request(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), None))), PermissionState::Granted);
      prompt_value.set(false);
      assert_eq!(perms.net.request(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)))), PermissionState::Granted);
      prompt_value.set(true);
      assert_eq!(perms.env.request(Some("HOME")), PermissionState::Granted);
      assert_eq!(perms.env.query(None), PermissionState::Prompt);
      prompt_value.set(false);
      assert_eq!(perms.env.request(Some("HOME")), PermissionState::Granted);
      prompt_value.set(true);
      let sys_desc = |name: &str| SysDescriptor::parse(name.to_string()).unwrap();
      assert_eq!(perms.sys.request(Some(&sys_desc("hostname"))), PermissionState::Granted);
      assert_eq!(perms.sys.query(None), PermissionState::Prompt);
      prompt_value.set(false);
      assert_eq!(perms.sys.request(Some(&sys_desc("hostname"))), PermissionState::Granted);
      prompt_value.set(true);
      let run_query = RunQueryDescriptor::Path(PathQueryDescriptor::new_known_absolute(Cow::Owned(PathBuf::from("/deno"))).with_requested("deno".to_string()));
      assert_eq!(perms.run.request(Some(&run_query)), PermissionState::Granted);
      assert_eq!(perms.run.query(None), PermissionState::Prompt);
      prompt_value.set(false);
      assert_eq!(perms.run.request(Some(&run_query)), PermissionState::Granted);
      assert_eq!(perms_no_prompt.read.request(Some(&read_query("/foo"))), PermissionState::Denied);
    };
  }

  #[test]
  fn test_revoke() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo", "/foo/baz"]),
        allow_write: Some(svec!["/foo", "/foo/baz"]),
        allow_ffi: Some(svec!["/foo", "/foo/baz"]),
        allow_net: Some(svec!["127.0.0.1", "127.0.0.1:8000"]),
        allow_env: Some(svec!["HOME"]),
        allow_sys: Some(svec!["hostname"]),
        allow_run: Some(svec!["/deno"]),
        ..Default::default()
      },
    )
    .unwrap();
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };
    let write_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_write()
    };
    let ffi_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_ffi()
    };
    #[rustfmt::skip]
    {
      assert_eq!(perms.read.revoke(Some(&read_query("/foo/bar"))), PermissionState::Prompt);
      assert_eq!(perms.read.query(Some(&read_query("/foo"))), PermissionState::Prompt);
      assert_eq!(perms.read.query(Some(&read_query("/foo/baz"))), PermissionState::Granted);
      assert_eq!(perms.write.revoke(Some(&write_query("/foo/bar"))), PermissionState::Prompt);
      assert_eq!(perms.write.query(Some(&write_query("/foo"))), PermissionState::Prompt);
      assert_eq!(perms.write.query(Some(&write_query("/foo/baz"))), PermissionState::Granted);
      assert_eq!(perms.ffi.revoke(Some(&ffi_query("/foo/bar"))), PermissionState::Prompt);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo"))), PermissionState::Prompt);
      assert_eq!(perms.ffi.query(Some(&ffi_query("/foo/baz"))), PermissionState::Granted);
      assert_eq!(perms.net.revoke(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), Some(9000)))), PermissionState::Prompt);
      assert_eq!(perms.net.query(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), None))), PermissionState::Prompt);
      assert_eq!(perms.net.query(Some(&NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)))), PermissionState::Granted);
      assert_eq!(perms.env.revoke(Some("HOME")), PermissionState::Prompt);
      assert_eq!(perms.env.revoke(Some("hostname")), PermissionState::Prompt);
      let run_query = RunQueryDescriptor::Path(PathQueryDescriptor::new_known_absolute(Cow::Owned(PathBuf::from("/deno"))).with_requested("deno".to_string()));
      assert_eq!(perms.run.revoke(Some(&run_query)), PermissionState::Prompt);
    };
  }

  #[test]
  fn test_check() {
    set_prompter(Box::new(TestPrompter));
    let mut perms = Permissions::none_with_prompt();
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };
    let write_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_write()
    };
    let ffi_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_ffi()
    };

    prompt_value.set(true);
    assert!(perms.read.check(&read_query("/foo"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.read.check(&read_query("/foo"), None).is_ok());
    assert!(perms.read.check(&read_query("/bar"), None).is_err());

    prompt_value.set(true);
    assert!(perms.write.check(&write_query("/foo"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.write.check(&write_query("/foo"), None).is_ok());
    assert!(perms.write.check(&write_query("/bar"), None).is_err());

    prompt_value.set(true);
    assert!(perms.ffi.check(&ffi_query("/foo"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.ffi.check(&ffi_query("/foo"), None).is_ok());
    assert!(perms.ffi.check(&ffi_query("/bar"), None).is_err());

    prompt_value.set(true);
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)),
          None
        )
        .is_ok()
    );
    prompt_value.set(false);
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)),
          None
        )
        .is_ok()
    );
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8001)),
          None
        )
        .is_err()
    );
    assert!(
      perms
        .net
        .check(&NetDescriptor(Host::must_parse("127.0.0.1"), None), None)
        .is_err()
    );
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("deno.land"), Some(8000)),
          None
        )
        .is_err()
    );
    assert!(
      perms
        .net
        .check(&NetDescriptor(Host::must_parse("deno.land"), None), None)
        .is_err()
    );

    let cwd = sys_traits::impls::RealSys.env_current_dir().unwrap();
    prompt_value.set(true);
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(
              cwd.join("cat")
            ))
            .with_requested("cat".to_string()),
          ),
          None
        )
        .is_ok()
    );
    prompt_value.set(false);
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(
              cwd.join("cat")
            ))
            .with_requested("cat".to_string())
          ),
          None
        )
        .is_ok()
    );
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(cwd.join("ls")))
              .with_requested("ls".to_string())
          ),
          None
        )
        .is_err()
    );

    prompt_value.set(true);
    assert!(perms.env.check("HOME", None).is_ok());
    prompt_value.set(false);
    assert!(perms.env.check("HOME", None).is_ok());
    assert!(perms.env.check("PATH", None).is_err());

    prompt_value.set(true);
    assert!(perms.env.check("hostname", None).is_ok());
    prompt_value.set(false);
    assert!(perms.env.check("hostname", None).is_ok());
    assert!(perms.env.check("osRelease", None).is_err());
  }

  #[test]
  fn test_check_fail() {
    set_prompter(Box::new(TestPrompter));
    let mut perms = Permissions::none_with_prompt();
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };
    let write_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_write()
    };
    let ffi_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_ffi()
    };

    prompt_value.set(false);
    assert!(perms.read.check(&read_query("/foo"), None).is_err());
    prompt_value.set(true);
    assert!(perms.read.check(&read_query("/foo"), None).is_err());
    assert!(perms.read.check(&read_query("/bar"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.read.check(&read_query("/bar"), None).is_ok());

    prompt_value.set(false);
    assert!(perms.write.check(&write_query("/foo"), None).is_err());
    prompt_value.set(true);
    assert!(perms.write.check(&write_query("/foo"), None).is_err());
    assert!(perms.write.check(&write_query("/bar"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.write.check(&write_query("/bar"), None).is_ok());

    prompt_value.set(false);
    assert!(perms.ffi.check(&ffi_query("/foo"), None).is_err());
    prompt_value.set(true);
    assert!(perms.ffi.check(&ffi_query("/foo"), None).is_err());
    assert!(perms.ffi.check(&ffi_query("/bar"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.ffi.check(&ffi_query("/bar"), None).is_ok());

    prompt_value.set(false);
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)),
          None
        )
        .is_err()
    );
    prompt_value.set(true);
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8000)),
          None
        )
        .is_err()
    );
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8001)),
          None
        )
        .is_ok()
    );
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("deno.land"), Some(8000)),
          None
        )
        .is_ok()
    );
    prompt_value.set(false);
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("127.0.0.1"), Some(8001)),
          None
        )
        .is_ok()
    );
    assert!(
      perms
        .net
        .check(
          &NetDescriptor(Host::must_parse("deno.land"), Some(8000)),
          None
        )
        .is_ok()
    );

    prompt_value.set(false);
    let cwd = sys_traits::impls::RealSys.env_current_dir().unwrap();
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(
              cwd.join("cat")
            ))
            .with_requested("cat".to_string())
          ),
          None
        )
        .is_err()
    );
    prompt_value.set(true);
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(
              cwd.join("cat")
            ))
            .with_requested("cat".to_string())
          ),
          None
        )
        .is_err()
    );
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(cwd.join("ls")))
              .with_requested("ls".to_string())
          ),
          None
        )
        .is_ok()
    );
    prompt_value.set(false);
    assert!(
      perms
        .run
        .check(
          &RunQueryDescriptor::Path(
            PathQueryDescriptor::new_known_absolute(Cow::Owned(cwd.join("ls")))
              .with_requested("ls".to_string())
          ),
          None
        )
        .is_ok()
    );

    prompt_value.set(false);
    assert!(perms.env.check("HOME", None).is_err());
    prompt_value.set(true);
    assert!(perms.env.check("HOME", None).is_err());
    assert!(perms.env.check("PATH", None).is_ok());
    prompt_value.set(false);
    assert!(perms.env.check("PATH", None).is_ok());

    prompt_value.set(false);
    let sys_desc = |name: &str| SysDescriptor::parse(name.to_string()).unwrap();
    assert!(perms.sys.check(&sys_desc("hostname"), None).is_err());
    prompt_value.set(true);
    assert!(perms.sys.check(&sys_desc("hostname"), None).is_err());
    assert!(perms.sys.check(&sys_desc("osRelease"), None).is_ok());
    prompt_value.set(false);
    assert!(perms.sys.check(&sys_desc("osRelease"), None).is_ok());
  }

  #[test]
  #[cfg(windows)]
  fn test_env_windows() {
    set_prompter(Box::new(TestPrompter));
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let mut perms = Permissions::allow_all();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("HOME"))])),
        None,
        false,
      )
    };

    prompt_value.set(true);
    assert!(perms.env.check("HOME", None).is_ok());
    prompt_value.set(false);
    assert!(perms.env.check("HOME", None).is_ok());
    assert!(perms.env.check("hOmE", None).is_ok());

    assert_eq!(perms.env.revoke(Some("HomE")), PermissionState::Prompt);
  }

  #[test]
  fn test_env_wildcards() {
    set_prompter(Box::new(TestPrompter));
    let _prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let mut perms = Permissions::allow_all();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("HOME_*"))])),
        None,
        false,
      )
    };
    assert_eq!(perms.env.query(Some("HOME")), PermissionState::Prompt);
    assert_eq!(perms.env.query(Some("HOME_")), PermissionState::Granted);
    assert_eq!(perms.env.query(Some("HOME_TEST")), PermissionState::Granted);

    // assert no privilege escalation
    let parser = TestPermissionDescriptorParser;
    assert!(
      perms
        .env
        .create_child_permissions(
          ChildUnaryPermissionArg::GrantedList(vec!["HOME_SUB".to_string()]),
          |value| parser.parse_env_descriptor(value).map(Some),
        )
        .is_ok()
    );
    assert!(
      perms
        .env
        .create_child_permissions(
          ChildUnaryPermissionArg::GrantedList(vec!["HOME*".to_string()]),
          |value| parser.parse_env_descriptor(value).map(Some),
        )
        .is_err()
    );
    assert!(
      perms
        .env
        .create_child_permissions(
          ChildUnaryPermissionArg::GrantedList(vec!["OUTSIDE".to_string()]),
          |value| parser.parse_env_descriptor(value).map(Some),
        )
        .is_err()
    );
    assert!(
      perms
        .env
        .create_child_permissions(
          // ok because this is a subset of HOME_*
          ChildUnaryPermissionArg::GrantedList(vec!["HOME_S*".to_string()]),
          |value| parser.parse_env_descriptor(value).map(Some),
        )
        .is_ok()
    );
    {
      let mut perms = Permissions::none_without_prompt();
      perms.env = UnaryPermission {
        granted_global: false,
        ..Permissions::new_unary(
          Some(Vec::from([
            EnvDescriptor::new(Cow::Borrowed("PREFIX_ALLOWED*")),
            EnvDescriptor::new(Cow::Borrowed("PREFIX_EXPLICIT_ALLOWED")),
          ])),
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("PREFIX*"))])),
          false,
        )
      };
      assert_eq!(
        perms.env.query(Some("PREFIX_TEST")),
        PermissionState::Denied
      );
      assert_eq!(
        perms.env.query(Some("PREFIX_ALLOWED_TEST")),
        PermissionState::Granted
      );
      assert_eq!(
        perms.env.query(Some("PREFIX_EXPLICIT_ALLOWED")),
        PermissionState::Granted
      );
    }
  }

  #[test]
  fn test_env_ignore() {
    set_prompter(Box::new(TestPrompter));
    let _prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    {
      let mut perms = Permissions::none_without_prompt();
      perms.env = UnaryPermission {
        granted_global: false,
        ..Permissions::new_unary_with_ignore(
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("ALLOWED_*"))])),
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("DENIED_*"))])),
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("IGNORED_*"))])),
          false,
        )
      };
      assert_eq!(
        perms.env.query(Some("ALLOWED_TEST")),
        PermissionState::Granted
      );
      assert_eq!(
        perms.env.query(Some("IGNORED_TEST")),
        PermissionState::Ignored
      );
      assert_eq!(
        perms.env.query(Some("DENIED_TEST")),
        PermissionState::Denied
      );
    }
    {
      let mut perms = Permissions::none_without_prompt();
      perms.env = UnaryPermission {
        granted_global: false,
        ..Permissions::new_unary_with_ignore(
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed(
            "PREFIX_ALLOWED*",
          ))])),
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("PREFIX*"))])),
          Some(Vec::from([EnvDescriptor::new(Cow::Borrowed(
            "PREFIX_IGNORED*",
          ))])),
          false,
        )
      };
      assert_eq!(
        perms.env.query(Some("PREFIX_TEST")),
        PermissionState::Denied
      );
      assert_eq!(
        perms.env.query(Some("PREFIX_IGNORED_TEST")),
        PermissionState::Ignored
      );
      assert_eq!(
        perms.env.query(Some("PREFIX_ALLOWED_TEST")),
        PermissionState::Granted
      );
    }
  }

  #[test]
  fn test_read_ignore() {
    set_prompter(Box::new(TestPrompter));
    let _prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let parser = TestPermissionDescriptorParser;
    {
      let mut perms = Permissions::none_without_prompt();
      perms.read = UnaryPermission {
        granted_global: false,
        ..Permissions::new_unary_with_ignore(
          Some(Vec::from([ReadDescriptor(
            parser.join_path_with_root("allowed"),
          )])),
          Some(Vec::from([ReadDescriptor(
            parser.join_path_with_root("denied"),
          )])),
          Some(Vec::from([ReadDescriptor(
            parser.join_path_with_root("ignored"),
          )])),
          false,
        )
      };
      let allowed_query = parser
        .parse_path_query(Cow::Borrowed(Path::new("/allowed")))
        .unwrap()
        .into_read();
      assert_eq!(
        perms.read.query(Some(&allowed_query)),
        PermissionState::Granted
      );
      let ignored_query = parser
        .parse_path_query(Cow::Borrowed(Path::new("/ignored")))
        .unwrap()
        .into_read();
      assert_eq!(
        perms.read.query(Some(&ignored_query)),
        PermissionState::Ignored
      );
      let denied_query = parser
        .parse_path_query(Cow::Borrowed(Path::new("/denied")))
        .unwrap()
        .into_read();
      assert_eq!(
        perms.read.query(Some(&denied_query)),
        PermissionState::Denied
      );
    }
    {
      let mut perms = Permissions::none_without_prompt();
      perms.read = UnaryPermission {
        granted_global: false,
        ..Permissions::new_unary_with_ignore(
          Some(Vec::from([ReadDescriptor(
            parser.join_path_with_root("prefix/allowed"),
          )])),
          Some(Vec::from([ReadDescriptor(
            parser.join_path_with_root("prefix"),
          )])),
          Some(Vec::from([ReadDescriptor(
            parser.join_path_with_root("prefix/ignored"),
          )])),
          false,
        )
      };
      let denied_query = parser
        .parse_path_query(Cow::Borrowed(Path::new("/prefix/test")))
        .unwrap()
        .into_read();
      assert_eq!(
        perms.read.query(Some(&denied_query)),
        PermissionState::Denied
      );
      let ignored_query = parser
        .parse_path_query(Cow::Borrowed(Path::new("/prefix/ignored/test")))
        .unwrap()
        .into_read();
      assert_eq!(
        perms.read.query(Some(&ignored_query)),
        PermissionState::Ignored
      );
      let allowed_query = parser
        .parse_path_query(Cow::Borrowed(Path::new("/prefix/allowed/test")))
        .unwrap()
        .into_read();
      assert_eq!(
        perms.read.query(Some(&allowed_query)),
        PermissionState::Granted
      );
    }
  }

  #[test]
  fn test_check_partial_denied() {
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(vec![]),
        deny_write: Some(svec!["/foo/bar"]),
        ..Default::default()
      },
    )
    .unwrap();

    let write_query = parser
      .parse_path_query(Cow::Borrowed(Path::new("/foo")))
      .unwrap()
      .into_write();
    perms.write.check_partial(&write_query, None).unwrap();
    assert!(perms.write.check(&write_query, None).is_err());
  }

  // Regression test for https://github.com/denoland/deno/issues/27622.
  // Querying a path that is an ancestor of a denied path must succeed for
  // single-path read/write operations (`check_partial`), even though the
  // strict `check` continues to reject it.
  #[test]
  fn test_check_partial_ancestor_of_deny() {
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec!["/mnt"]),
        allow_write: Some(vec![]),
        deny_write: Some(svec!["/foo/bar"]),
        ..Default::default()
      },
    )
    .unwrap();

    let root_read = parser
      .parse_path_query(Cow::Borrowed(Path::new("/")))
      .unwrap()
      .into_read();
    perms.read.check_partial(&root_read, None).unwrap();
    assert!(perms.read.check(&root_read, None).is_err());

    let foo_write = parser
      .parse_path_query(Cow::Borrowed(Path::new("/foo")))
      .unwrap()
      .into_write();
    perms.write.check_partial(&foo_write, None).unwrap();
    assert!(perms.write.check(&foo_write, None).is_err());

    // The actually-denied path is still denied under partial semantics.
    let mnt_read = parser
      .parse_path_query(Cow::Borrowed(Path::new("/mnt")))
      .unwrap()
      .into_read();
    assert!(perms.read.check_partial(&mnt_read, None).is_err());
    let mnt_sub_read = parser
      .parse_path_query(Cow::Borrowed(Path::new("/mnt/sub")))
      .unwrap()
      .into_read();
    assert!(perms.read.check_partial(&mnt_sub_read, None).is_err());
  }

  // Recursive remove must keep strict deny semantics: `check_write` rejects an
  // ancestor of a denied path, while the partial checks used by single-path ops
  // (`check_write_partial`, `check_open`) allow it. Without this, a recursive
  // `Ende.remove("/foo", { recursive: true })` under `--deny-write=/foo/bar`
  // would delete the denied descendant.
  #[test]
  fn test_check_write_strict_for_recursive_remove() {
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(vec![]),
        deny_write: Some(svec!["/foo/bar"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Strict write check (used by recursive remove) rejects the ancestor.
    assert!(
      perms
        .check_write(Cow::Borrowed(Path::new("/foo")), "Deno.removeSync()")
        .is_err(),
      "recursive remove of an ancestor of a denied path must be blocked"
    );

    // Partial checks (used by non-recursive remove and other single-path ops)
    // allow the ancestor.
    perms
      .check_write_partial(
        Cow::Borrowed(Path::new("/foo")),
        "Deno.removeSync()",
      )
      .unwrap();
    perms
      .check_open(
        Cow::Borrowed(Path::new("/foo")),
        OpenAccessKind::WriteNoFollow,
        Some("api"),
      )
      .unwrap();

    // The denied path itself is rejected by every variant.
    assert!(
      perms
        .check_write(Cow::Borrowed(Path::new("/foo/bar")), "Deno.removeSync()")
        .is_err()
    );
    assert!(
      perms
        .check_write_partial(
          Cow::Borrowed(Path::new("/foo/bar")),
          "Deno.removeSync()"
        )
        .is_err()
    );
  }

  // A rename moves everything inside a folder, so it needs the strict read
  // check: an ancestor of a denied or ignored read path is refused, while
  // `check_open` (single-path ops) allows it. (Ende only.)
  #[test]
  fn test_check_read_strict_for_rename() {
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec!["/foo/bar"]),
        ignore_read: Some(svec!["/baz/qux"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    for ancestor in ["/foo", "/", "/baz"] {
      let err = perms
        .check_read(Cow::Borrowed(Path::new(ancestor)), "Ende.renameSync()")
        .unwrap_err();
      assert!(
        matches!(
          err,
          PermissionCheckError::PermissionDenied(PermissionDeniedError {
            state: PermissionState::DeniedPartial,
            ..
          })
        ),
        "{ancestor}: {err:?}"
      );
      perms
        .check_open(
          Cow::Borrowed(Path::new(ancestor)),
          OpenAccessKind::ReadNoFollow,
          Some("api"),
        )
        .unwrap();
    }
    assert!(
      perms
        .check_read(Cow::Borrowed(Path::new("/foo/bar/x")), "api")
        .is_err()
    );
    // An ignored path itself reads as missing, as for `check_open`.
    assert!(matches!(
      perms.check_read(Cow::Borrowed(Path::new("/baz/qux")), "api"),
      Err(PermissionCheckError::Io(_))
    ));
    perms
      .check_read(Cow::Borrowed(Path::new("/foo/other")), "api")
      .unwrap();
  }

  #[test]
  fn test_check_allow_global_deny_global() {
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(vec![]),
        allow_write: Some(vec![]),
        deny_write: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();

    assert!(perms.read.check_all(None).is_err());
    let read_query = parser
      .parse_path_query(Cow::Borrowed(Path::new("/foo")))
      .unwrap()
      .into_read();
    assert!(perms.read.check(&read_query, None).is_err());

    assert!(perms.write.check_all(None).is_err());
    let write_query = parser
      .parse_path_query(Cow::Borrowed(Path::new("/foo")))
      .unwrap()
      .into_write();
    assert!(perms.write.check(&write_query, None).is_err());
  }

  #[test]
  fn test_net_fully_qualified_domain_name() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec!["allowed.domain", "1.1.1.1"]),
        deny_net: Some(svec!["denied.domain", "2.2.2.2"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);
    let cases = [
      ("allowed.domain.", true),
      ("1.1.1.1", true),
      ("denied.domain.", false),
      ("2.2.2.2", false),
    ];

    for (host, is_ok) in cases {
      assert_eq!(perms.check_net(&(host, None), "api").is_ok(), is_ok);
    }
  }

  #[test]
  fn test_net_ip_subnet() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec!["10.0.0.0/24"]),
        deny_net: Some(svec!["192.168.1.0/24", "172.16.0.0/12"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);
    let cases = [
      ("10.0.0.1", true),
      ("192.168.1.1", false),
      ("172.16.0.1", false),
    ];

    for (host, is_ok) in cases {
      assert_eq!(perms.check_net(&(host, None), "api").is_ok(), is_ok);
    }
  }

  #[test]
  fn test_net_ipv4_mapped_ipv6() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;

    // Deny an IPv4 address, verify IPv4-mapped IPv6 form is also denied
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(vec![]),
        deny_net: Some(svec!["127.0.0.1"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Direct IPv4 is denied
    assert!(perms.check_net(&("127.0.0.1", None), "api").is_err());
    // IPv4-mapped IPv6 form must also be denied
    assert!(perms.check_net(&("::ffff:127.0.0.1", None), "api").is_err());
    // Regular IPv6 loopback is a different address, should be allowed
    assert!(perms.check_net(&("::1", None), "api").is_ok());
    // Other IPv4 addresses should be allowed
    assert!(perms.check_net(&("192.168.1.1", None), "api").is_ok());

    // Allow an IPv4-mapped IPv6, verify it's accessible via IPv4 too
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec!["[::ffff:10.0.0.1]"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    assert!(perms.check_net(&("10.0.0.1", None), "api").is_ok());
    assert!(perms.check_net(&("::ffff:10.0.0.1", None), "api").is_ok());

    // Port-qualified: deny 127.0.0.1:8080, verify IPv4-mapped form
    // with port is also denied (exercises the SocketAddr parse path)
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(vec![]),
        deny_net: Some(svec!["127.0.0.1:8080"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    assert!(perms.check_net(&("127.0.0.1", Some(8080)), "api").is_err());
    assert!(
      perms
        .check_net(&("::ffff:127.0.0.1", Some(8080)), "api")
        .is_err()
    );
    // Different port should be allowed
    assert!(
      perms
        .check_net(&("::ffff:127.0.0.1", Some(9090)), "api")
        .is_ok()
    );
  }

  #[test]
  fn test_deserialize_child_permissions_arg() {
    set_prompter(Box::new(TestPrompter));
    assert_eq!(
      ChildPermissionsArg::inherit(),
      ChildPermissionsArg {
        env: ChildUnaryPermissionArg::Inherit,
        net: ChildUnaryPermissionArg::Inherit,
        ffi: ChildUnaryPermissionArg::Inherit,
        import: ChildUnaryPermissionArg::Inherit,
        read: ChildUnaryPermissionArg::Inherit,
        run: ChildUnaryPermissionArg::Inherit,
        sys: ChildUnaryPermissionArg::Inherit,
        write: ChildUnaryPermissionArg::Inherit,
      }
    );
    assert_eq!(
      ChildPermissionsArg::none(),
      ChildPermissionsArg {
        env: ChildUnaryPermissionArg::NotGranted,
        net: ChildUnaryPermissionArg::NotGranted,
        ffi: ChildUnaryPermissionArg::NotGranted,
        import: ChildUnaryPermissionArg::NotGranted,
        read: ChildUnaryPermissionArg::NotGranted,
        run: ChildUnaryPermissionArg::NotGranted,
        sys: ChildUnaryPermissionArg::NotGranted,
        write: ChildUnaryPermissionArg::NotGranted,
      }
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!("inherit")).unwrap(),
      ChildPermissionsArg::inherit()
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!("none")).unwrap(),
      ChildPermissionsArg::none()
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!({})).unwrap(),
      ChildPermissionsArg::none()
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!({
        "env": ["foo", "bar"],
      }))
      .unwrap(),
      ChildPermissionsArg {
        env: ChildUnaryPermissionArg::GrantedList(svec!["foo", "bar"]),
        ..ChildPermissionsArg::none()
      }
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!({
        "env": true,
        "net": true,
        "ffi": true,
        "import": true,
        "read": true,
        "run": true,
        "sys": true,
        "write": true,
      }))
      .unwrap(),
      ChildPermissionsArg {
        env: ChildUnaryPermissionArg::Granted,
        net: ChildUnaryPermissionArg::Granted,
        ffi: ChildUnaryPermissionArg::Granted,
        import: ChildUnaryPermissionArg::Granted,
        read: ChildUnaryPermissionArg::Granted,
        run: ChildUnaryPermissionArg::Granted,
        sys: ChildUnaryPermissionArg::Granted,
        write: ChildUnaryPermissionArg::Granted,
      }
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!({
        "env": false,
        "net": false,
        "ffi": false,
        "import": false,
        "read": false,
        "run": false,
        "sys": false,
        "write": false,
      }))
      .unwrap(),
      ChildPermissionsArg {
        env: ChildUnaryPermissionArg::NotGranted,
        net: ChildUnaryPermissionArg::NotGranted,
        ffi: ChildUnaryPermissionArg::NotGranted,
        import: ChildUnaryPermissionArg::NotGranted,
        read: ChildUnaryPermissionArg::NotGranted,
        run: ChildUnaryPermissionArg::NotGranted,
        sys: ChildUnaryPermissionArg::NotGranted,
        write: ChildUnaryPermissionArg::NotGranted,
      }
    );
    assert_eq!(
      serde_json::from_value::<ChildPermissionsArg>(json!({
        "env": ["foo", "bar"],
        "net": ["foo", "bar:8000"],
        "ffi": ["foo", "file:///bar/baz"],
        "import": ["example.com"],
        "read": ["foo", "file:///bar/baz"],
        "run": ["foo", "file:///bar/baz", "./qux"],
        "sys": ["hostname", "osRelease"],
        "write": ["foo", "file:///bar/baz"],
      }))
      .unwrap(),
      ChildPermissionsArg {
        env: ChildUnaryPermissionArg::GrantedList(svec!["foo", "bar"]),
        net: ChildUnaryPermissionArg::GrantedList(svec!["foo", "bar:8000"]),
        ffi: ChildUnaryPermissionArg::GrantedList(svec![
          "foo",
          "file:///bar/baz"
        ]),
        import: ChildUnaryPermissionArg::GrantedList(svec!["example.com"]),
        read: ChildUnaryPermissionArg::GrantedList(svec![
          "foo",
          "file:///bar/baz"
        ]),
        run: ChildUnaryPermissionArg::GrantedList(svec![
          "foo",
          "file:///bar/baz",
          "./qux"
        ]),
        sys: ChildUnaryPermissionArg::GrantedList(svec![
          "hostname",
          "osRelease"
        ]),
        write: ChildUnaryPermissionArg::GrantedList(svec![
          "foo",
          "file:///bar/baz"
        ]),
      }
    );
  }

  #[test]
  fn test_create_child_permissions() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let main_perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_env: Some(vec![]),
        allow_net: Some(svec!["*.foo", "bar"]),
        ..Default::default()
      },
    )
    .unwrap();
    let main_perms = PermissionsContainer::new(Arc::new(parser), main_perms);
    assert_eq!(
      main_perms
        .create_child_permissions(ChildPermissionsArg {
          env: ChildUnaryPermissionArg::Inherit,
          net: ChildUnaryPermissionArg::GrantedList(svec!["foo"]),
          ffi: ChildUnaryPermissionArg::NotGranted,
          ..ChildPermissionsArg::none()
        })
        .unwrap()
        .inner
        .lock()
        .clone(),
      Permissions {
        env: Permissions::new_unary(Some(Vec::new()), None, false),
        net: Permissions::new_unary(
          Some(Vec::from([NetDescriptor::parse_for_list("foo").unwrap()])),
          None,
          false
        ),
        ..Permissions::none_without_prompt()
      }
    );
    assert!(
      main_perms
        .create_child_permissions(ChildPermissionsArg {
          net: ChildUnaryPermissionArg::Granted,
          ..ChildPermissionsArg::none()
        })
        .is_err()
    );
    assert!(
      main_perms
        .create_child_permissions(ChildPermissionsArg {
          net: ChildUnaryPermissionArg::GrantedList(svec!["foo", "bar", "baz"]),
          ..ChildPermissionsArg::none()
        })
        .is_err()
    );
    assert!(
      main_perms
        .create_child_permissions(ChildPermissionsArg {
          ffi: ChildUnaryPermissionArg::GrantedList(svec!["foo"]),
          ..ChildPermissionsArg::none()
        })
        .is_err()
    );
  }

  #[test]
  fn test_create_child_permissions_with_prompt() {
    set_prompter(Box::new(TestPrompter));
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let main_perms = Permissions::from_options(
      &TestPermissionDescriptorParser,
      &PermissionsOptions {
        prompt: true,
        ..Default::default()
      },
    )
    .unwrap();
    let main_perms = PermissionsContainer::new(
      Arc::new(TestPermissionDescriptorParser),
      main_perms,
    );
    prompt_value.set(true);
    let worker_perms = main_perms
      .create_child_permissions(ChildPermissionsArg {
        read: ChildUnaryPermissionArg::Granted,
        run: ChildUnaryPermissionArg::GrantedList(svec!["foo", "bar"]),
        ..ChildPermissionsArg::none()
      })
      .unwrap();
    assert_eq!(
      main_perms.inner.lock().clone(),
      worker_perms.inner.lock().clone()
    );
    assert_eq!(
      main_perms
        .inner
        .lock()
        .run
        .descriptors
        .iter()
        .filter_map(|d| match d {
          UnaryPermissionDesc::Granted(d) => Some(d.clone()),
          _ => None,
        })
        .collect::<Vec<_>>(),
      Vec::from([
        AllowRunDescriptor(PathDescriptor::new_known_absolute(Cow::Owned(
          PathBuf::from("/bar")
        ))),
        AllowRunDescriptor(PathDescriptor::new_known_absolute(Cow::Owned(
          PathBuf::from("/foo")
        ))),
      ])
    );
  }

  #[test]
  fn test_create_child_permissions_with_inherited_denied_list() {
    set_prompter(Box::new(TestPrompter));
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    let parser = TestPermissionDescriptorParser;
    let main_perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        prompt: true,
        ..Default::default()
      },
    )
    .unwrap();
    let main_perms =
      PermissionsContainer::new(Arc::new(parser.clone()), main_perms);
    prompt_value.set(false);
    assert!(
      main_perms
        .inner
        .lock()
        .write
        .check(
          &parser
            .parse_path_query(Cow::Borrowed(Path::new("foo")))
            .unwrap()
            .into_write(),
          None
        )
        .is_err()
    );
    let worker_perms = main_perms
      .create_child_permissions(ChildPermissionsArg::none())
      .unwrap();
    assert_eq!(
      worker_perms
        .inner
        .lock()
        .write
        .descriptors
        .iter()
        .filter_map(|d| match d {
          UnaryPermissionDesc::FlagDenied(d) => Some(d.clone()),
          _ => None,
        })
        .collect::<Vec<_>>(),
      main_perms
        .inner
        .lock()
        .write
        .descriptors
        .iter()
        .filter_map(|d| match d {
          UnaryPermissionDesc::FlagDenied(d) => Some(d.clone()),
          _ => None,
        })
        .collect::<Vec<_>>()
    );
  }

  #[test]
  fn test_host_parse_for_query() {
    let hosts = &[
      ("deno.land", Some(Host::Fqdn(fqdn!("deno.land")))),
      ("DENO.land", Some(Host::Fqdn(fqdn!("deno.land")))),
      ("deno.land.", Some(Host::Fqdn(fqdn!("deno.land")))),
      (
        "1.1.1.1",
        Some(Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)))),
      ),
      (
        "::1",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1)))),
      ),
      (
        "[::1]",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1)))),
      ),
      ("[::1", None),
      ("::1]", None),
      ("deno. land", None),
      ("1. 1.1.1", None),
      ("1.1.1.1.", None),
      ("1::1.", None),
      ("deno.land.", Some(Host::Fqdn(fqdn!("deno.land")))),
      (".deno.land", None),
      ("*.deno.land", None),
      // IPv4-mapped IPv6 addresses are normalized to IPv4
      (
        "::ffff:1.1.1.1",
        Some(Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)))),
      ),
      (
        "[::ffff:127.0.0.1]",
        Some(Host::Ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)))),
      ),
      // IPv6 addresses with zone indices
      (
        "fe80::1%18",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
      (
        "[fe80::1%18]",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
      (
        "fe80::1%eth0",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
      (
        "[fe80::1%eth0]",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
    ];

    for (host_str, expected) in hosts {
      assert_eq!(
        Host::parse_for_query(host_str).ok(),
        *expected,
        "{host_str}"
      );
    }
  }

  #[test]
  fn test_host_parse_for_list() {
    let hosts = &[
      ("deno.land", Some(Host::Fqdn(fqdn!("deno.land")))),
      (
        "*.deno.land",
        Some(Host::FqdnWithSubdomainWildcard(fqdn!("deno.land"))),
      ),
      ("DENO.land", Some(Host::Fqdn(fqdn!("deno.land")))),
      ("deno.land.", Some(Host::Fqdn(fqdn!("deno.land")))),
      (
        "1.1.1.1",
        Some(Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)))),
      ),
      (
        "::1",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1)))),
      ),
      (
        "[::1]",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1)))),
      ),
      ("[::1", None),
      ("::1]", None),
      ("deno. land", None),
      ("1. 1.1.1", None),
      ("1.1.1.1.", None),
      ("1::1.", None),
      ("deno.land.", Some(Host::Fqdn(fqdn!("deno.land")))),
      (".deno.land", None),
      // IPv4-mapped IPv6 addresses are normalized to IPv4
      (
        "::ffff:1.1.1.1",
        Some(Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)))),
      ),
      (
        "[::ffff:127.0.0.1]",
        Some(Host::Ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)))),
      ),
      // IPv6 addresses with zone indices
      (
        "fe80::1%18",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
      (
        "[fe80::1%18]",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
      (
        "fe80::1%eth0",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
      (
        "[fe80::1%eth0]",
        Some(Host::Ip(IpAddr::V6(Ipv6Addr::new(
          0xfe80, 0, 0, 0, 0, 0, 0, 1,
        )))),
      ),
    ];

    for (host_str, expected) in hosts {
      assert_eq!(Host::parse_for_list(host_str).ok(), *expected, "{host_str}");
    }
  }

  #[test]
  fn test_net_descriptor_parse_for_query() {
    let cases = &[
      (
        "deno.land",
        Some(NetDescriptor(Host::Fqdn(fqdn!("deno.land")), None)),
      ),
      (
        "DENO.land",
        Some(NetDescriptor(Host::Fqdn(fqdn!("deno.land")), None)),
      ),
      (
        "deno.land:8000",
        Some(NetDescriptor(Host::Fqdn(fqdn!("deno.land")), Some(8000))),
      ),
      ("*.deno.land", None),
      ("deno.land:", None),
      ("deno.land:a", None),
      ("deno. land:a", None),
      ("deno.land.: a", None),
      (
        "1.1.1.1",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))),
          None,
        )),
      ),
      ("1.1.1.1.", None),
      ("1.1.1.1..", None),
      (
        "1.1.1.1:8000",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))),
          Some(8000),
        )),
      ),
      ("::", None),
      (":::80", None),
      ("::80", None),
      (
        "[::]",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 0))),
          None,
        )),
      ),
      ("[::1", None),
      ("::1]", None),
      ("::1]", None),
      ("[::1]:", None),
      ("[::1]:a", None),
      (
        "[::1]:443",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1))),
          Some(443),
        )),
      ),
      ("", None),
      ("deno.land..", None),
      // IPv6 addresses with zone indices (bracketed with port)
      (
        "[fe80::1%18]:1234",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
          Some(1234),
        )),
      ),
      (
        "[fe80::1%eth0]:8080",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
          Some(8080),
        )),
      ),
    ];

    for (input, expected) in cases {
      assert_eq!(
        NetDescriptor::parse_for_query(input).ok(),
        *expected,
        "'{input}'"
      );
    }
  }

  #[test]
  fn test_net_descriptor_parse_for_list() {
    let cases = &[
      (
        "deno.land",
        Some(NetDescriptor(Host::Fqdn(fqdn!("deno.land")), None)),
      ),
      (
        "DENO.land",
        Some(NetDescriptor(Host::Fqdn(fqdn!("deno.land")), None)),
      ),
      (
        "deno.land:8000",
        Some(NetDescriptor(Host::Fqdn(fqdn!("deno.land")), Some(8000))),
      ),
      (
        "*.deno.land",
        Some(NetDescriptor(
          Host::FqdnWithSubdomainWildcard(fqdn!("deno.land")),
          None,
        )),
      ),
      ("deno.land:", None),
      ("deno.land:a", None),
      ("deno. land:a", None),
      ("deno.land.: a", None),
      (
        "1.1.1.1",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))),
          None,
        )),
      ),
      ("1.1.1.1.", None),
      ("1.1.1.1..", None),
      (
        "1.1.1.1:8000",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))),
          Some(8000),
        )),
      ),
      ("::", None),
      (":::80", None),
      ("::80", None),
      (
        "[::]",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 0))),
          None,
        )),
      ),
      ("[::1", None),
      ("::1]", None),
      ("::1]", None),
      ("[::1]:", None),
      ("[::1]:a", None),
      (
        "[::1]:443",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0, 0, 1))),
          Some(443),
        )),
      ),
      ("", None),
      ("deno.land..", None),
      // IPv6 addresses with zone indices (bracketed with port)
      (
        "[fe80::1%18]:1234",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
          Some(1234),
        )),
      ),
      (
        "[fe80::1%eth0]:8080",
        Some(NetDescriptor(
          Host::Ip(IpAddr::V6(Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1))),
          Some(8080),
        )),
      ),
      // Unix socket rules are POSIX paths on every host (including Windows
      // `ende compile --target=linux`). Lexically normalize `.`/`..` at parse
      // time so the rule matches the call-side path.
      (
        "unix:/var/run/docker.sock",
        Some(NetDescriptor(
          Host::UnixSocket(PathBuf::from("/var/run/docker.sock")),
          None,
        )),
      ),
      (
        "unix:/var/run/../run/./docker.sock",
        Some(NetDescriptor(
          Host::UnixSocket(PathBuf::from("/var/run/docker.sock")),
          None,
        )),
      ),
      ("unix:", None),
      ("unix:relative.sock", None),
      #[cfg(unix)]
      ("unix:C:\\sockets\\app.sock", None),
      #[cfg(windows)]
      (
        r"unix:C:\sockets\app.sock",
        Some(NetDescriptor(
          Host::UnixSocket(
            normalize_path(Cow::Owned(PathBuf::from(r"C:\sockets\app.sock")))
              .into_owned(),
          ),
          None,
        )),
      ),
      #[cfg(windows)]
      (
        r"unix:\\.\pipe\app",
        Some(NetDescriptor(
          Host::UnixSocket(PathBuf::from(r"\\.\pipe\app")),
          None,
        )),
      ),
      #[cfg(windows)]
      (r"unix:\foo", None),
    ];

    for (input, expected) in cases {
      assert_eq!(
        NetDescriptor::parse_for_list(input).ok(),
        *expected,
        "'{input}'"
      );
    }
  }

  #[cfg(windows)]
  #[test]
  fn test_net_unix_named_pipe_match() {
    // Same construction as PermissionsContainer::check_net_unix_socket:
    // the query is the call-side path, not re-parsed as a unix: rule.
    let allow = NetDescriptor::parse_for_list(r"unix:\\.\pipe\app").unwrap();
    let query_hit =
      NetDescriptor(Host::UnixSocket(PathBuf::from(r"\\.\pipe\app")), None);
    let query_miss =
      NetDescriptor(Host::UnixSocket(PathBuf::from(r"\\.\pipe\other")), None);
    assert!(query_hit.matches_allow(&allow));
    assert!(!query_miss.matches_allow(&allow));
  }

  #[cfg(windows)]
  #[test]
  fn test_unix_leading_backslash_error() {
    let err = NetDescriptor::parse_for_list(r"unix:\foo").unwrap_err();
    let msg = err.to_string();
    assert!(
      msg.contains("leading '\\' is not an absolute path"),
      "{msg}"
    );
  }

  #[test]
  fn test_denies_run_name() {
    let cases = [
      #[cfg(windows)]
      ("deno", "C:\\deno.exe", true),
      #[cfg(windows)]
      ("deno", "C:\\sub\\deno.cmd", true),
      #[cfg(windows)]
      ("deno", "C:\\sub\\DeNO.cmd", true),
      #[cfg(windows)]
      ("DEno", "C:\\sub\\deno.cmd", true),
      #[cfg(windows)]
      ("deno", "C:\\other\\sub\\deno.batch", true),
      #[cfg(windows)]
      ("deno", "C:\\other\\sub\\deno", true),
      #[cfg(windows)]
      ("denort", "C:\\other\\sub\\deno.exe", false),
      ("deno", "/home/test/deno", true),
      ("deno", "/home/test/denot", false),
    ];
    for (name, cmd_path, denies) in cases {
      assert_eq!(
        denies_run_name(name, Path::new(cmd_path)),
        denies,
        "{} {}",
        name,
        cmd_path
      );
    }
  }

  #[test]
  fn test_env_check_all() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_env: Some(vec![]),
        deny_env: Some(svec!["FOO"]),
        ..Default::default()
      },
    )
    .unwrap();

    assert!(perms.env.check_all().is_err());
  }

  #[test]
  fn test_env_sorting() {
    let mut items = vec![
      EnvDescriptor::new("TEST".into()),
      EnvDescriptor::new("TEST*".into()),
      EnvDescriptor::new("TEST2*".into()),
      EnvDescriptor::new("TEST_TEST".into()),
    ];
    items.sort_by(|a, b| a.cmp_allow(b));
    assert_eq!(
      items
        .into_iter()
        .map(|i| match i {
          EnvDescriptor::Name(name) => name.inner,
          EnvDescriptor::PrefixPattern(name) => format!("{}*", name.inner),
        })
        .collect::<Vec<_>>(),
      vec![
        "TEST".to_string(),
        "TEST_TEST".to_string(),
        "TEST2*".to_string(),
        "TEST*".to_string(),
      ]
    )
  }

  #[test]
  fn test_format_display_name() {
    assert_eq!(format_display_name(Cow::Borrowed("123")), "\"123\"");
    assert_eq!(format_display_name(Cow::Borrowed("<other>")), "<other>");
  }

  #[test]
  fn test_path_ordering_multiple_allows_and_denies() {
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };

    // Test multiple overlapping allows and denies
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo/bar/baz", "/foo/qux"]),
        deny_read: Some(svec!["/foo/bar", "/foo"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Most specific allow wins over less specific denies
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar/baz"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar/baz/file.txt"))),
      PermissionState::Granted
    );

    // Deny /foo/bar blocks this
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar/other"))),
      PermissionState::Denied
    );

    // Allow /foo/qux works despite deny /foo
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/qux"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/qux/file.txt"))),
      PermissionState::Granted
    );

    // Deny /foo blocks everything else under /foo
    assert_eq!(
      perms.read.query(Some(&read_query("/foo"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/other"))),
      PermissionState::Denied
    );

    // Unrelated path is prompt
    assert_eq!(
      perms.read.query(Some(&read_query("/bar"))),
      PermissionState::Prompt
    );
  }

  #[test]
  fn test_env_ordering_multiple_patterns() {
    // Test multiple overlapping env patterns
    let mut perms = Permissions::none_without_prompt();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([
          EnvDescriptor::new(Cow::Borrowed("NODE_ENV")),
          EnvDescriptor::new(Cow::Borrowed("NODE_DEBUG_*")),
          EnvDescriptor::new(Cow::Borrowed("DENO_*")),
        ])),
        Some(Vec::from([
          EnvDescriptor::new(Cow::Borrowed("NODE_*")),
          EnvDescriptor::new(Cow::Borrowed("DENO_SECRET")),
        ])),
        true,
      )
    };

    // Exact match NODE_ENV beats pattern NODE_*
    assert_eq!(perms.env.query(Some("NODE_ENV")), PermissionState::Granted);

    // More specific pattern NODE_DEBUG_* beats less specific NODE_*
    assert_eq!(
      perms.env.query(Some("NODE_DEBUG_NATIVE")),
      PermissionState::Granted
    );

    // NODE_* deny blocks other NODE_ vars
    assert_eq!(perms.env.query(Some("NODE_PATH")), PermissionState::Denied);
    assert_eq!(
      perms.env.query(Some("NODE_OPTIONS")),
      PermissionState::Denied
    );

    // DENO_* allow works for most vars
    assert_eq!(perms.env.query(Some("DENO_DIR")), PermissionState::Granted);

    // But DENO_SECRET exact deny overrides DENO_* allow
    assert_eq!(
      perms.env.query(Some("DENO_SECRET")),
      PermissionState::Denied
    );

    assert_eq!(perms.env.query(Some("PATH")), PermissionState::Prompt);
  }

  #[test]
  fn test_env_ordering_nested_patterns() {
    // Test increasingly specific patterns
    let mut perms = Permissions::none_without_prompt();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([
          EnvDescriptor::new(Cow::Borrowed("PREFIX_SUBPREFIX_ALLOWED*")),
          EnvDescriptor::new(Cow::Borrowed("PREFIX_ALLOWED*")),
        ])),
        Some(Vec::from([
          EnvDescriptor::new(Cow::Borrowed("PREFIX_SUBPREFIX*")),
          EnvDescriptor::new(Cow::Borrowed("PREFIX*")),
        ])),
        false,
      )
    };

    // Most specific allow pattern wins
    assert_eq!(
      perms.env.query(Some("PREFIX_SUBPREFIX_ALLOWED_VAR")),
      PermissionState::Granted
    );

    // Less specific deny blocks this
    assert_eq!(
      perms.env.query(Some("PREFIX_SUBPREFIX_OTHER")),
      PermissionState::Denied
    );

    // Medium specific allow wins
    assert_eq!(
      perms.env.query(Some("PREFIX_ALLOWED_VAR")),
      PermissionState::Granted
    );

    // Least specific deny blocks everything else
    assert_eq!(
      perms.env.query(Some("PREFIX_OTHER")),
      PermissionState::Denied
    );
  }

  #[test]
  fn test_net_ordering_with_ports() {
    let parser = TestPermissionDescriptorParser;

    // Test that host:port combinations are properly ordered
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec!["example.com:8080", "example.com:443"]),
        deny_net: Some(svec!["example.com"]),
        ..Default::default()
      },
    )
    .unwrap();

    assert_eq!(
      perms.net.query(Some(&NetDescriptor(
        Host::must_parse("example.com"),
        Some(8080)
      ))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.net.query(Some(&NetDescriptor(
        Host::must_parse("example.com"),
        Some(443)
      ))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.net.query(Some(&NetDescriptor(
        Host::must_parse("example.com"),
        Some(20)
      ))),
      PermissionState::Denied
    );
    assert_eq!(
      perms
        .net
        .query(Some(&NetDescriptor(Host::must_parse("example.com"), None))),
      PermissionState::Denied
    );
  }

  #[test]
  fn test_path_ordering_same_specificity() {
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };

    // When allow and deny have the same path, deny should win
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo/bar"]),
        deny_read: Some(svec!["/foo/bar"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Deny should take precedence when specificity is equal
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar/file.txt"))),
      PermissionState::Denied
    );
  }

  #[test]
  fn test_env_ordering_same_specificity() {
    // When allow and deny have the same env var, deny should win
    let mut perms = Permissions::none_without_prompt();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("TEST_VAR"))])),
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("TEST_VAR"))])),
        false,
      )
    };

    // Deny should take precedence
    assert_eq!(perms.env.query(Some("TEST_VAR")), PermissionState::Denied);
  }

  #[test]
  fn test_env_ordering_pattern_same_specificity() {
    // When allow and deny have the same pattern, deny should win
    let mut perms = Permissions::none_without_prompt();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("TEST_*"))])),
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("TEST_*"))])),
        false,
      )
    };

    // Deny should take precedence
    assert_eq!(perms.env.query(Some("TEST_VAR")), PermissionState::Denied);
    assert_eq!(
      perms.env.query(Some("TEST_ANOTHER")),
      PermissionState::Denied
    );
  }

  #[test]
  fn test_path_ordering_sibling_directories() {
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };

    // Test sibling directories (unrelated paths)
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo/a"]),
        deny_read: Some(svec!["/foo/b"]),
        ..Default::default()
      },
    )
    .unwrap();

    assert_eq!(
      perms.read.query(Some(&read_query("/foo/a"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/a/file.txt"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/b"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/b/file.txt"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/c"))),
      PermissionState::Prompt
    );
  }

  #[test]
  fn test_write_ordering_deep_nesting() {
    let parser = TestPermissionDescriptorParser;
    let write_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_write()
    };

    // Test deeply nested paths with multiple levels
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(svec!["/a/b/c/d/e/f"]),
        deny_write: Some(svec!["/a/b/c", "/a/b/c/d/e"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Most specific allow wins
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b/c/d/e/f"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b/c/d/e/f/g"))),
      PermissionState::Granted
    );

    // Deny at /a/b/c/d/e blocks this level
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b/c/d/e"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b/c/d/e/other"))),
      PermissionState::Denied
    );

    // Deny at /a/b/c blocks broader access
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b/c"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b/c/d"))),
      PermissionState::Denied
    );

    // Parent paths are prompt
    assert_eq!(
      perms.write.query(Some(&write_query("/a/b"))),
      PermissionState::Prompt
    );
  }

  #[test]
  fn test_ffi_ordering_similar_paths() {
    let parser = TestPermissionDescriptorParser;
    let ffi_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_ffi()
    };

    // Test paths that share common prefixes but aren't ancestors
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_ffi: Some(svec!["/usr/lib/custom", "/usr/lib64"]),
        deny_ffi: Some(svec!["/usr/lib"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Allow should work for specific paths
    assert_eq!(
      perms.ffi.query(Some(&ffi_query("/usr/lib/custom"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms
        .ffi
        .query(Some(&ffi_query("/usr/lib/custom/mylib.so"))),
      PermissionState::Granted
    );

    // /usr/lib64 is not under /usr/lib, so should be prompt (not denied)
    assert_eq!(
      perms.ffi.query(Some(&ffi_query("/usr/lib64"))),
      PermissionState::Granted
    );

    // Deny blocks /usr/lib
    assert_eq!(
      perms.ffi.query(Some(&ffi_query("/usr/lib"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.ffi.query(Some(&ffi_query("/usr/lib/other.so"))),
      PermissionState::Denied
    );
  }

  #[test]
  fn test_env_ordering_empty_prefix_pattern() {
    // Test edge case: what if someone tries a pattern that matches everything?
    let mut perms = Permissions::none_without_prompt();
    perms.env = UnaryPermission {
      granted_global: false,
      ..Permissions::new_unary(
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed(
          "ALLOWED_VAR",
        ))])),
        Some(Vec::from([EnvDescriptor::new(Cow::Borrowed("ALLOWED_*"))])),
        false,
      )
    };

    // Exact name ALLOWED_VAR should win over pattern ALLOWED_*
    assert_eq!(
      perms.env.query(Some("ALLOWED_VAR")),
      PermissionState::Granted
    );

    // Pattern ALLOWED_* should deny others
    assert_eq!(
      perms.env.query(Some("ALLOWED_OTHER")),
      PermissionState::Denied
    );
  }

  #[test]
  fn test_cmp_read_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(parser.parse_read_descriptor(text).unwrap())
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<ReadDescriptor>(
        parser.parse_read_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<ReadDescriptor>(
        parser.parse_read_descriptor(text).unwrap(),
      )
    };

    // Test path hierarchy: child < parent for granted
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/foo/bar/baz"),
      &parse_granted("/foo/bar"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/a/b/c/d"),
      &parse_granted("/a"),
      Ordering::Less,
    );

    // Test path hierarchy: child < parent for flag denied
    check_comparison(
      &parse_flag_denied("/foo/bar"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/foo/bar/baz"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Less,
    );

    // Test path hierarchy: child < parent for prompt denied
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_prompt_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar/baz"),
      &parse_prompt_denied("/foo/bar"),
      Ordering::Less,
    );

    // Test equal paths with same type
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo/bar"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("/foo/bar"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_prompt_denied("/foo/bar"),
      Ordering::Equal,
    );

    // Test unrelated paths (lexicographic ordering)
    check_comparison(
      &parse_granted("/aaa"),
      &parse_granted("/bbb"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/xyz"),
      &parse_granted("/abc"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/aaa"),
      &parse_flag_denied("/zzz"),
      Ordering::Less,
    );

    // Test different types with same path
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("/foo"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/foo"),
      &parse_prompt_denied("/foo"),
      Ordering::Less,
    );

    // Test different types with parent/child relationship
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/foo"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_granted("/foo"),
      Ordering::Less,
    );

    // Test root vs subdirectories
    check_comparison(
      &parse_granted("/"),
      &parse_granted("/foo"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/"),
      &parse_flag_denied("/foo"),
      Ordering::Greater,
    );

    // Test deeply nested paths
    check_comparison(
      &parse_granted("/a/b/c/d/e/f"),
      &parse_granted("/a/b/c"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/a/b/c"),
      &parse_granted("/a/b/d"),
      Ordering::Less,
    );

    // Test paths with similar prefixes but different branches
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo/baz"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/prefix123"),
      &parse_granted("/prefix456"),
      Ordering::Less,
    );

    // Test two deny types with different descriptors (non-equal paths)
    check_comparison(
      &parse_flag_denied("/aaa"),
      &parse_prompt_denied("/bbb"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/xyz"),
      &parse_prompt_denied("/abc"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_flag_denied("/foo/baz"),
      Ordering::Less,
    );

    // Test transitivity: FlagDenied < PromptDenied < Granted with same path
    check_comparison(
      &parse_flag_denied("/test"),
      &parse_prompt_denied("/test"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/test"),
      &parse_granted("/test"),
      Ordering::Less,
    );
    // Transitive: FlagDenied < Granted
    check_comparison(
      &parse_flag_denied("/test"),
      &parse_granted("/test"),
      Ordering::Less,
    );

    // Test mixed types with sibling paths
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_prompt_denied("/foo/baz"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/foo/aaa"),
      &parse_granted("/foo/zzz"),
      Ordering::Less,
    );

    // Test PromptDenied(child) vs FlagDenied(parent)
    check_comparison(
      &parse_prompt_denied("/foo/bar/baz"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/a/b/c"),
      &parse_flag_denied("/a/b"),
      Ordering::Less,
    );
  }

  #[test]
  fn test_cmp_write_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(parser.parse_write_descriptor(text).unwrap())
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<WriteDescriptor>(
        parser.parse_write_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<WriteDescriptor>(
        parser.parse_write_descriptor(text).unwrap(),
      )
    };

    // Test path hierarchy: child < parent for granted
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/foo/bar/baz"),
      &parse_granted("/foo/bar"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/a/b/c/d"),
      &parse_granted("/a"),
      Ordering::Less,
    );

    // Test path hierarchy: child < parent for flag denied
    check_comparison(
      &parse_flag_denied("/foo/bar"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/foo/bar/baz"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Less,
    );

    // Test path hierarchy: child < parent for prompt denied
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_prompt_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar/baz"),
      &parse_prompt_denied("/foo/bar"),
      Ordering::Less,
    );

    // Test equal paths with same type
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo/bar"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("/foo/bar"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_prompt_denied("/foo/bar"),
      Ordering::Equal,
    );

    // Test unrelated paths (lexicographic ordering)
    check_comparison(
      &parse_granted("/aaa"),
      &parse_granted("/bbb"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/xyz"),
      &parse_granted("/abc"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/aaa"),
      &parse_flag_denied("/zzz"),
      Ordering::Less,
    );

    // Test different types with same path
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("/foo"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/foo"),
      &parse_prompt_denied("/foo"),
      Ordering::Less,
    );

    // Test different types with parent/child relationship
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/foo"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_granted("/foo"),
      Ordering::Less,
    );

    // Test root vs subdirectories
    check_comparison(
      &parse_granted("/"),
      &parse_granted("/foo"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/"),
      &parse_flag_denied("/foo"),
      Ordering::Greater,
    );

    // Test deeply nested paths
    check_comparison(
      &parse_granted("/a/b/c/d/e/f"),
      &parse_granted("/a/b/c"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/a/b/c"),
      &parse_granted("/a/b/d"),
      Ordering::Less,
    );

    // Test paths with similar prefixes but different branches
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo/baz"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/prefix123"),
      &parse_granted("/prefix456"),
      Ordering::Less,
    );

    // Test two deny types with different descriptors
    check_comparison(
      &parse_flag_denied("/aaa"),
      &parse_prompt_denied("/bbb"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_flag_denied("/foo/baz"),
      Ordering::Less,
    );

    // Test PromptDenied(child) vs FlagDenied(parent)
    check_comparison(
      &parse_prompt_denied("/foo/bar/baz"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
  }

  #[test]
  fn test_cmp_net_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(parser.parse_net_descriptor(text).unwrap())
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<NetDescriptor>(
        parser.parse_net_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<NetDescriptor>(
        parser.parse_net_descriptor(text).unwrap(),
      )
    };

    // Test host hierarchy: more specific < less specific for granted
    check_comparison(
      &parse_granted("example.com:8080"),
      &parse_granted("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("sub.example.com"),
      &parse_granted("example.com"),
      Ordering::Less,
    );

    // Test host hierarchy: more specific < less specific for flag denied
    check_comparison(
      &parse_flag_denied("example.com:8080"),
      &parse_flag_denied("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("sub.example.com"),
      &parse_flag_denied("example.com"),
      Ordering::Less,
    );

    // Test host hierarchy: more specific < less specific for prompt denied
    check_comparison(
      &parse_prompt_denied("example.com:8080"),
      &parse_prompt_denied("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("sub.example.com"),
      &parse_prompt_denied("example.com"),
      Ordering::Less,
    );

    // Test equal descriptors with same type
    check_comparison(
      &parse_granted("example.com:8080"),
      &parse_granted("example.com:8080"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("example.com"),
      &parse_flag_denied("example.com"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("example.com:443"),
      &parse_prompt_denied("example.com:443"),
      Ordering::Equal,
    );

    // Test unrelated hosts (lexicographic ordering)
    check_comparison(
      &parse_granted("aaa.com"),
      &parse_granted("bbb.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("xyz.org"),
      &parse_granted("abc.org"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("aaa.com"),
      &parse_flag_denied("zzz.com"),
      Ordering::Less,
    );

    // Test different types with same descriptor
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("example.com"),
      &parse_granted("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("example.com"),
      &parse_granted("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("example.com"),
      &parse_prompt_denied("example.com"),
      Ordering::Less,
    );

    // Test different types with hierarchy relationship
    check_comparison(
      &parse_granted("example.com:8080"),
      &parse_flag_denied("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("example.com"),
      &parse_flag_denied("example.com:8080"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("example.com:8080"),
      &parse_granted("example.com"),
      Ordering::Less,
    );

    // Test port variations
    check_comparison(
      &parse_granted("example.com:80"),
      &parse_granted("example.com:443"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("example.com:9000"),
      &parse_granted("example.com:8080"),
      Ordering::Greater,
    );

    // Test IP addresses
    check_comparison(
      &parse_granted("127.0.0.1:8080"),
      &parse_granted("127.0.0.1"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("192.168.1.1"),
      &parse_granted("10.0.0.1"),
      Ordering::Greater,
    );

    // Test IPv6 addresses
    check_comparison(
      &parse_granted("[::1]:8080"),
      &parse_granted("[::1]"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("[2001:db8::1]"),
      &parse_granted("[::1]"),
      Ordering::Greater,
    );

    // Test two deny types with different hosts
    check_comparison(
      &parse_flag_denied("aaa.com"),
      &parse_prompt_denied("bbb.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("example.com:8080"),
      &parse_flag_denied("example.com:9000"),
      Ordering::Less,
    );

    // Test PromptDenied(specific) vs FlagDenied(general)
    check_comparison(
      &parse_prompt_denied("sub.example.com"),
      &parse_flag_denied("example.com"),
      Ordering::Less,
    );
  }

  #[test]
  fn test_cmp_env_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(parser.parse_env_descriptor(text).unwrap())
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<EnvDescriptor>(
        parser.parse_env_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<EnvDescriptor>(
        parser.parse_env_descriptor(text).unwrap(),
      )
    };

    // Test variable name ordering for granted
    check_comparison(
      &parse_granted("AAA"),
      &parse_granted("BBB"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("XYZ"),
      &parse_granted("ABC"),
      Ordering::Greater,
    );

    // Test variable name ordering for flag denied
    check_comparison(
      &parse_flag_denied("HOME"),
      &parse_flag_denied("PATH"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("ZZZ"),
      &parse_flag_denied("AAA"),
      Ordering::Greater,
    );

    // Test variable name ordering for prompt denied
    check_comparison(
      &parse_prompt_denied("FOO"),
      &parse_prompt_denied("BAR"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("TEST_VAR"),
      &parse_prompt_denied("TEST_VAR2"),
      Ordering::Less,
    );

    // Test equal descriptors with same type
    check_comparison(
      &parse_granted("PATH"),
      &parse_granted("PATH"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("HOME"),
      &parse_flag_denied("HOME"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("USER"),
      &parse_prompt_denied("USER"),
      Ordering::Equal,
    );

    // Test different types with same variable
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("PATH"),
      &parse_granted("PATH"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("PATH"),
      &parse_granted("PATH"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("PATH"),
      &parse_prompt_denied("PATH"),
      Ordering::Less,
    );

    // Test different types with different variables
    check_comparison(
      &parse_granted("AAA"),
      &parse_flag_denied("BBB"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("AAA"),
      &parse_granted("BBB"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("XXX"),
      &parse_granted("AAA"),
      Ordering::Greater,
    );

    // Test common environment variables
    check_comparison(
      &parse_granted("HOME"),
      &parse_granted("PATH"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("USER"),
      &parse_granted("HOME"),
      Ordering::Greater,
    );

    // Test two deny types with different variables
    check_comparison(
      &parse_flag_denied("AAA"),
      &parse_prompt_denied("ZZZ"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("HOME"),
      &parse_flag_denied("PATH"),
      Ordering::Less,
    );
  }

  #[test]
  fn test_cmp_sys_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(parser.parse_sys_descriptor(text).unwrap())
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<SysDescriptor>(
        parser.parse_sys_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<SysDescriptor>(
        parser.parse_sys_descriptor(text).unwrap(),
      )
    };

    // Test system info kind ordering for granted
    check_comparison(
      &parse_granted("hostname"),
      &parse_granted("osRelease"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("uid"),
      &parse_granted("hostname"),
      Ordering::Greater,
    );

    // Test system info kind ordering for flag denied
    check_comparison(
      &parse_flag_denied("cpus"),
      &parse_flag_denied("loadavg"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("osRelease"),
      &parse_flag_denied("cpus"),
      Ordering::Greater,
    );

    // Test system info kind ordering for prompt denied
    check_comparison(
      &parse_prompt_denied("hostname"),
      &parse_prompt_denied("loadavg"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("uid"),
      &parse_prompt_denied("gid"),
      Ordering::Greater,
    );

    // Test equal descriptors with same type
    check_comparison(
      &parse_granted("hostname"),
      &parse_granted("hostname"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("osRelease"),
      &parse_flag_denied("osRelease"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("cpus"),
      &parse_prompt_denied("cpus"),
      Ordering::Equal,
    );

    // Test different types with same kind
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("hostname"),
      &parse_granted("hostname"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("hostname"),
      &parse_granted("hostname"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("hostname"),
      &parse_prompt_denied("hostname"),
      Ordering::Less,
    );

    // Test different types with different kinds
    check_comparison(
      &parse_granted("cpus"),
      &parse_flag_denied("loadavg"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("cpus"),
      &parse_granted("loadavg"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("uid"),
      &parse_granted("hostname"),
      Ordering::Less,
    );

    // Test various system info kinds
    check_comparison(
      &parse_granted("gid"),
      &parse_granted("uid"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("loadavg"),
      &parse_granted("hostname"),
      Ordering::Greater,
    );

    // Test two deny types with different kinds
    check_comparison(
      &parse_flag_denied("cpus"),
      &parse_prompt_denied("uid"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("hostname"),
      &parse_flag_denied("osRelease"),
      Ordering::Less,
    );
  }

  #[test]
  fn test_cmp_ffi_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(parser.parse_ffi_descriptor(text).unwrap())
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<FfiDescriptor>(
        parser.parse_ffi_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<FfiDescriptor>(
        parser.parse_ffi_descriptor(text).unwrap(),
      )
    };

    // Test path hierarchy: child < parent for granted
    check_comparison(
      &parse_granted("/foo/bar"),
      &parse_granted("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/foo/bar/baz.so"),
      &parse_granted("/foo/bar"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/lib/native/module.so"),
      &parse_granted("/lib"),
      Ordering::Less,
    );

    // Test path hierarchy: child < parent for flag denied
    check_comparison(
      &parse_flag_denied("/foo/bar"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/foo/bar/baz.dylib"),
      &parse_flag_denied("/foo/bar"),
      Ordering::Less,
    );

    // Test path hierarchy: child < parent for prompt denied
    check_comparison(
      &parse_prompt_denied("/foo/bar"),
      &parse_prompt_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar/baz.dll"),
      &parse_prompt_denied("/foo/bar"),
      Ordering::Less,
    );

    // Test equal paths with same type
    check_comparison(
      &parse_granted("/lib/native.so"),
      &parse_granted("/lib/native.so"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("/lib/native.so"),
      &parse_flag_denied("/lib/native.so"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("/lib/native.so"),
      &parse_prompt_denied("/lib/native.so"),
      Ordering::Equal,
    );

    // Test unrelated paths (lexicographic ordering)
    check_comparison(
      &parse_granted("/aaa/lib.so"),
      &parse_granted("/bbb/lib.so"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/xyz/lib.so"),
      &parse_granted("/abc/lib.so"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/aaa/lib.so"),
      &parse_flag_denied("/zzz/lib.so"),
      Ordering::Less,
    );

    // Test different types with same path
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("/lib/native.so"),
      &parse_granted("/lib/native.so"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/lib/native.so"),
      &parse_granted("/lib/native.so"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("/lib/native.so"),
      &parse_prompt_denied("/lib/native.so"),
      Ordering::Less,
    );

    // Test different types with parent/child relationship
    check_comparison(
      &parse_granted("/foo/bar/lib.so"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/foo"),
      &parse_flag_denied("/foo/bar/lib.so"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar/lib.so"),
      &parse_granted("/foo"),
      Ordering::Less,
    );

    // Test root vs subdirectories
    check_comparison(
      &parse_granted("/"),
      &parse_granted("/foo"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("/"),
      &parse_flag_denied("/foo"),
      Ordering::Greater,
    );

    // Test deeply nested paths
    check_comparison(
      &parse_granted("/a/b/c/d/e/f.so"),
      &parse_granted("/a/b/c"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/a/b/c"),
      &parse_granted("/a/b/d"),
      Ordering::Less,
    );

    // Test paths with similar prefixes but different branches
    check_comparison(
      &parse_granted("/foo/bar.so"),
      &parse_granted("/foo/baz.so"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("/lib/native1.so"),
      &parse_granted("/lib/native2.so"),
      Ordering::Less,
    );

    // Test two deny types with different paths
    check_comparison(
      &parse_flag_denied("/aaa/lib.so"),
      &parse_prompt_denied("/bbb/lib.so"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("/foo/bar.so"),
      &parse_flag_denied("/foo/baz.so"),
      Ordering::Less,
    );

    // Test PromptDenied(child) vs FlagDenied(parent)
    check_comparison(
      &parse_prompt_denied("/foo/bar/lib.so"),
      &parse_flag_denied("/foo"),
      Ordering::Less,
    );
  }

  #[test]
  fn test_cmp_import_descriptors() {
    let parser = TestPermissionDescriptorParser;
    let parse_granted = |text: &str| {
      UnaryPermissionDesc::Granted(
        parser.parse_import_descriptor(text).unwrap(),
      )
    };
    let parse_flag_denied = |text: &str| {
      UnaryPermissionDesc::FlagDenied::<ImportDescriptor>(
        parser.parse_import_descriptor(text).unwrap(),
      )
    };
    let parse_prompt_denied = |text: &str| {
      UnaryPermissionDesc::PromptDenied::<ImportDescriptor>(
        parser.parse_import_descriptor(text).unwrap(),
      )
    };

    // Test host hierarchy: more specific < less specific for granted
    check_comparison(
      &parse_granted("example.com:8080"),
      &parse_granted("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("sub.example.com"),
      &parse_granted("example.com"),
      Ordering::Less,
    );

    // Test host hierarchy: more specific < less specific for flag denied
    check_comparison(
      &parse_flag_denied("example.com:8080"),
      &parse_flag_denied("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("sub.example.com"),
      &parse_flag_denied("example.com"),
      Ordering::Less,
    );

    // Test host hierarchy: more specific < less specific for prompt denied
    check_comparison(
      &parse_prompt_denied("example.com:8080"),
      &parse_prompt_denied("example.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("sub.example.com"),
      &parse_prompt_denied("example.com"),
      Ordering::Less,
    );

    // Test equal descriptors with same type
    check_comparison(
      &parse_granted("deno.land"),
      &parse_granted("deno.land"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_flag_denied("deno.land"),
      &parse_flag_denied("deno.land"),
      Ordering::Equal,
    );
    check_comparison(
      &parse_prompt_denied("deno.land:443"),
      &parse_prompt_denied("deno.land:443"),
      Ordering::Equal,
    );

    // Test unrelated hosts (lexicographic ordering)
    check_comparison(
      &parse_granted("aaa.com"),
      &parse_granted("bbb.com"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("xyz.org"),
      &parse_granted("abc.org"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_flag_denied("aaa.com"),
      &parse_flag_denied("zzz.com"),
      Ordering::Less,
    );

    // Test different types with same descriptor
    // FlagDenied < PromptDenied < Granted (by kind_precedence)
    check_comparison(
      &parse_flag_denied("deno.land"),
      &parse_granted("deno.land"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("deno.land"),
      &parse_granted("deno.land"),
      Ordering::Less,
    );
    check_comparison(
      &parse_flag_denied("deno.land"),
      &parse_prompt_denied("deno.land"),
      Ordering::Less,
    );

    // Test different types with hierarchy relationship
    check_comparison(
      &parse_granted("deno.land:8080"),
      &parse_flag_denied("deno.land"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("deno.land"),
      &parse_flag_denied("deno.land:8080"),
      Ordering::Greater,
    );
    check_comparison(
      &parse_prompt_denied("deno.land:8080"),
      &parse_granted("deno.land"),
      Ordering::Less,
    );

    // Test port variations
    check_comparison(
      &parse_granted("deno.land:80"),
      &parse_granted("deno.land:443"),
      Ordering::Less,
    );
    check_comparison(
      &parse_granted("deno.land:9000"),
      &parse_granted("deno.land:8080"),
      Ordering::Greater,
    );

    // Test two deny types with different hosts
    check_comparison(
      &parse_flag_denied("aaa.land"),
      &parse_prompt_denied("zzz.land"),
      Ordering::Less,
    );
    check_comparison(
      &parse_prompt_denied("deno.land:8080"),
      &parse_flag_denied("deno.land:9000"),
      Ordering::Less,
    );

    // Test PromptDenied(specific) vs FlagDenied(general)
    check_comparison(
      &parse_prompt_denied("sub.deno.land"),
      &parse_flag_denied("deno.land"),
      Ordering::Less,
    );
  }

  #[track_caller]
  fn check_comparison<TAllowDesc: AllowDescriptor>(
    first: &UnaryPermissionDesc<TAllowDesc>,
    second: &UnaryPermissionDesc<TAllowDesc>,
    expected: Ordering,
  ) {
    assert_eq!(first.cmp(second), expected);
    assert_eq!(
      second.cmp(first),
      match expected {
        Ordering::Less => Ordering::Greater,
        Ordering::Greater => Ordering::Less,
        Ordering::Equal => Ordering::Equal,
      },
      "failed second to first"
    );
  }

  #[test]
  #[cfg(windows)]
  fn check_path_case_insensitive() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["C:\\Users\\Admin"]),
        deny_read: Some(svec!["C:\\Users\\Admin\\Secret"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Matching case should be allowed
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("C:\\Users\\Admin\\file.txt")),
          OpenAccessKind::Read,
          Some("api"),
        )
        .is_ok()
    );

    // Different case should also be allowed
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("c:\\users\\admin\\file.txt")),
          OpenAccessKind::Read,
          Some("api"),
        )
        .is_ok()
    );

    // Deny with matching case should block
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("C:\\Users\\Admin\\Secret\\data.txt")),
          OpenAccessKind::Read,
          Some("api"),
        )
        .is_err()
    );

    // Deny with different case should also block
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("c:\\users\\admin\\secret\\data.txt")),
          OpenAccessKind::Read,
          Some("api"),
        )
        .is_err()
    );
  }

  #[test]
  #[cfg(windows)]
  fn path_descriptor_verbatim_prefix_equivalent() {
    // A `\\?\` verbatim (extended-length) path and its regular form refer to
    // the same file, so the permission system must treat them as equal
    // (denoland/deno#18597).
    let regular = PathDescriptor::new_known_absolute(Cow::Borrowed(Path::new(
      "C:\\Users\\Admin",
    )));
    let verbatim = PathDescriptor::new_known_absolute(Cow::Borrowed(
      Path::new("\\\\?\\C:\\Users\\Admin"),
    ));
    assert_eq!(regular, verbatim);
    // The stored path is the simplified form, not the verbatim one.
    assert_eq!(verbatim.path, PathBuf::from("C:\\Users\\Admin"));

    // A `\\?\` query is contained by a grant made with the regular path...
    let query = PathQueryDescriptor::new_known_absolute(Cow::Borrowed(
      Path::new("\\\\?\\C:\\Users\\Admin\\file.txt"),
    ));
    assert!(query.starts_with(&regular));
    // ...and a regular query is contained by a grant made with a `\\?\` path.
    let query = PathQueryDescriptor::new_known_absolute(Cow::Borrowed(
      Path::new("C:\\Users\\Admin\\file.txt"),
    ));
    assert!(query.starts_with(&verbatim));

    // An unrelated verbatim path is not contained.
    let query = PathQueryDescriptor::new_known_absolute(Cow::Borrowed(
      Path::new("\\\\?\\C:\\Other\\file.txt"),
    ));
    assert!(!query.starts_with(&regular));
  }

  #[test]
  fn test_is_allow_all_edge_cases() {
    let parser = TestPermissionDescriptorParser;

    // granted_global alone => is_allow_all true
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.read.is_allow_all());

    // granted_global + flag_ignored_global => is_allow_all false
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        ignore_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());

    // granted_global + flag_denied_global => is_allow_all false
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());

    // granted_global + specific deny descriptor => is_allow_all false
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec!["/secret"]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());

    // granted_global + specific ignore descriptor => is_allow_all false
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        ignore_read: Some(svec!["/secret"]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());

    // specific allow only (not global) => is_allow_all false
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo"]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());

    // no permissions at all => is_allow_all false
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());
  }

  #[test]
  fn test_revoke_and_requery_state_transitions() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };

    // Revoke specific path, then query child path
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo"]),
        ..Default::default()
      },
    )
    .unwrap();
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar"))),
      PermissionState::Granted
    );
    perms.read.revoke(Some(&read_query("/foo")));
    // After revoking /foo, child path /foo/bar should also be prompt
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar"))),
      PermissionState::Prompt
    );

    // Revoke after prompt-granted
    let mut perms = Permissions::none_with_prompt();
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    prompt_value.set(true);
    assert_eq!(
      perms.read.request(Some(&read_query("/foo"))),
      PermissionState::Granted
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/foo"))),
      PermissionState::Granted
    );
    perms.read.revoke(Some(&read_query("/foo")));
    assert_eq!(
      perms.read.query(Some(&read_query("/foo"))),
      PermissionState::Prompt
    );

    // Revoke global, then check specific descriptor still denied
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec!["/secret"]),
        ..Default::default()
      },
    )
    .unwrap();
    assert_eq!(
      perms.read.query(Some(&read_query("/foo"))),
      PermissionState::Granted
    );
    perms.read.revoke(None);
    // /secret should still be denied (flag deny persists after revoke)
    assert_eq!(
      perms.read.query(Some(&read_query("/secret"))),
      PermissionState::Denied
    );
    // Other paths should be prompt after global revoke
    assert_eq!(
      perms.read.query(Some(&read_query("/foo"))),
      PermissionState::Prompt
    );
  }

  #[test]
  fn test_prompt_denied_accumulation_and_stronger_than() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };

    let mut perms = Permissions::none_with_prompt();
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();

    // Deny /foo at prompt, then check /foo/bar
    // Unlike flag denials, prompt denials use stronger_than_deny which only
    // blocks when the query path encompasses the denied path (parent of
    // denied), not child paths.
    prompt_value.set(false);
    assert_eq!(
      perms.read.request(Some(&read_query("/foo"))),
      PermissionState::Denied
    );
    // /foo/bar is a child of prompt-denied /foo, but prompt denials don't
    // propagate to children -- only flag denials do
    assert_eq!(
      perms.read.query(Some(&read_query("/foo/bar"))),
      PermissionState::Prompt
    );
    // /foo itself should still be denied
    assert_eq!(
      perms.read.query(Some(&read_query("/foo"))),
      PermissionState::Denied
    );

    // Deny /bar/baz at prompt, then check /bar (parent) -- parent
    // encompasses the denied child, so stronger_than_deny returns true
    prompt_value.set(false);
    assert_eq!(
      perms.read.request(Some(&read_query("/bar/baz"))),
      PermissionState::Denied
    );
    // Parent path /bar is "stronger than" prompt-deny of /bar/baz, so it
    // is also denied
    assert_eq!(
      perms.read.query(Some(&read_query("/bar"))),
      PermissionState::Denied
    );

    // Multiple prompt denials accumulate
    prompt_value.set(false);
    assert_eq!(
      perms.read.request(Some(&read_query("/x"))),
      PermissionState::Denied
    );
    prompt_value.set(false);
    assert_eq!(
      perms.read.request(Some(&read_query("/y"))),
      PermissionState::Denied
    );
    // Both should remain denied
    assert_eq!(
      perms.read.query(Some(&read_query("/x"))),
      PermissionState::Denied
    );
    assert_eq!(
      perms.read.query(Some(&read_query("/y"))),
      PermissionState::Denied
    );
    // Unrelated path still promptable
    assert_eq!(
      perms.read.query(Some(&read_query("/z"))),
      PermissionState::Prompt
    );
  }

  #[test]
  fn test_allow_deny_ignore_three_way_interaction() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let read_query = |path: &str| {
      parser
        .parse_path_query(Cow::Owned(PathBuf::from(path)))
        .unwrap()
        .into_read()
    };

    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/home"]),
        deny_read: Some(svec!["/home/secret"]),
        ignore_read: Some(svec!["/home/.cache"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Regular file under /home => allowed
    assert_eq!(
      perms.read.query(Some(&read_query("/home/file.txt"))),
      PermissionState::Granted
    );
    // File under /home/secret => denied
    assert_eq!(
      perms.read.query(Some(&read_query("/home/secret/key"))),
      PermissionState::Denied
    );
    // File under /home/.cache => ignored (stealth deny)
    assert_eq!(
      perms.read.query(Some(&read_query("/home/.cache/data"))),
      PermissionState::Ignored
    );
    // /home itself => GrantedPartial (has deny and ignore holes)
    assert_eq!(
      perms.read.query(Some(&read_query("/home"))),
      PermissionState::GrantedPartial
    );
    // Outside /home => prompt
    assert_eq!(
      perms.read.query(Some(&read_query("/etc/passwd"))),
      PermissionState::Prompt
    );
  }

  #[test]
  fn test_check_all_api_with_specific_allows_only() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;

    // Specific allows only (not global) => check_all should fail
    // (no prompt available)
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/foo"]),
        prompt: false,
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.read.check_all(None).is_err());

    // Global allow => check_all should succeed
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.read.check_all(None).is_ok());

    // Global allow + specific deny => check_all still succeeds because
    // check_desc uses AllowPartial::TreatAsGranted for non-partial checks
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec!["/secret"]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.read.check_all(None).is_ok());

    // Global allow + global deny => check_all should fail
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.read.check_all(None).is_err());

    // Prompt-granted paths only => check_all should fail (not global,
    // no prompt)
    let mut perms = Permissions::none_with_prompt();
    let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
    prompt_value.set(true);
    let read_query = parser
      .parse_path_query(Cow::Owned(PathBuf::from("/foo")))
      .unwrap()
      .into_read();
    assert!(perms.read.check(&read_query, None).is_ok());
    // Even though /foo was granted via prompt, check_all queries global
    // state. With prompt enabled it will try to prompt for global, and
    // the prompter returns true, so it grants global
    prompt_value.set(false);
    // Now prompter will deny the global prompt
    assert!(perms.read.check_all(None).is_err());
  }

  #[test]
  fn test_import_permission_check_and_deny() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;

    // Import with allow and deny
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_import: Some(svec!["deno.land:443", "jsr.io:443"]),
        deny_import: Some(svec!["evil.com:443"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Allowed host
    assert!(
      perms
        .import
        .check(
          &ImportDescriptor(NetDescriptor(
            Host::must_parse("deno.land"),
            Some(443)
          )),
          None,
        )
        .is_ok()
    );

    // Denied host
    assert!(
      perms
        .import
        .check(
          &ImportDescriptor(NetDescriptor(
            Host::must_parse("evil.com"),
            Some(443)
          )),
          None,
        )
        .is_err()
    );

    // Not in allow list => denied (no prompt)
    assert!(
      perms
        .import
        .check(
          &ImportDescriptor(NetDescriptor(
            Host::must_parse("unknown.com"),
            Some(443)
          )),
          None,
        )
        .is_err()
    );

    // Global import allow with deny override
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_import: Some(vec![]),
        deny_import: Some(svec!["evil.com:443"]),
        ..Default::default()
      },
    )
    .unwrap();

    // Allowed (global grant)
    assert!(
      perms
        .import
        .check(
          &ImportDescriptor(NetDescriptor(
            Host::must_parse("deno.land"),
            Some(443)
          )),
          None,
        )
        .is_ok()
    );

    // Denied (explicit deny overrides global allow)
    assert!(
      perms
        .import
        .check(
          &ImportDescriptor(NetDescriptor(
            Host::must_parse("evil.com"),
            Some(443)
          )),
          None,
        )
        .is_err()
    );

    // check_all with global allow + specific deny succeeds because
    // check_desc uses AllowPartial::TreatAsGranted
    assert!(perms.import.check_all().is_ok());

    // check_all with global allow + global deny fails
    let mut perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_import: Some(vec![]),
        deny_import: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.import.check_all().is_err());
  }

  #[test]
  fn test_check_open_read_write() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;

    // ReadWrite requires both read AND write
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/data"]),
        allow_write: Some(svec!["/data"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    // ReadWrite on allowed path => ok
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/data/file.txt")),
          OpenAccessKind::ReadWrite,
          Some("api"),
        )
        .is_ok()
    );

    // ReadWrite on path with only read => err
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(svec!["/readonly"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/readonly/file.txt")),
          OpenAccessKind::ReadWrite,
          Some("api"),
        )
        .is_err()
    );

    // ReadWrite on path with only write => err
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(svec!["/writeonly"]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/writeonly/file.txt")),
          OpenAccessKind::ReadWrite,
          Some("api"),
        )
        .is_err()
    );
  }

  #[test]
  fn test_allow_run_auto_deny_write() {
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_run: Some(svec!["/usr/bin/node"]),
        allow_write: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Writing to allowed run path should be denied
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/usr/bin/node")),
          OpenAccessKind::Write,
          Some("api"),
        )
        .is_err()
    );

    // Writing to other paths should be allowed (global write is granted)
    assert!(
      perms
        .check_open(
          Cow::Borrowed(Path::new("/tmp/file.txt")),
          OpenAccessKind::Write,
          Some("api"),
        )
        .is_ok()
    );
  }

  #[test]
  fn test_net_fqdn_with_subdomain_wildcard() {
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec!["*.example.com"]),
        deny_net: Some(svec!["*.evil.com"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Subdomain should match wildcard allow
    assert!(perms.check_net(&("sub.example.com", None), "api").is_ok());
    assert!(
      perms
        .check_net(&("deep.sub.example.com", None), "api")
        .is_ok()
    );

    // Bare domain DOES match wildcard: *.example.com matches example.com
    // because the fqdn crate's is_subdomain_of is inclusive (a domain is a
    // subdomain of itself). This is intentional and consistent with the
    // existing test_check_net_with_values test for *.discord.gg.
    assert!(perms.check_net(&("example.com", None), "api").is_ok());

    // Subdomain of denied wildcard should be denied
    assert!(perms.check_net(&("sub.evil.com", None), "api").is_err());

    // Bare domain also matches wildcard deny (same inclusive semantics)
    assert!(perms.check_net(&("evil.com", None), "api").is_err());

    // Unrelated domain should prompt (denied since no-prompt by default
    // in test)
    assert!(perms.check_net(&("other.com", None), "api").is_err());
  }

  #[cfg(unix)]
  #[test]
  fn test_net_unix_socket_path_equivalence() {
    // Regression test: on case-insensitive filesystems a case-variant
    // spelling of a socket path names the same socket, so it must not slip
    // past a `--deny-net=unix:<path>` rule.
    set_prompter(Box::new(TestPrompter));
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec![]),
        deny_net: Some(svec!["unix:/run/app/Control.sock"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    // Exact spelling is denied.
    assert!(
      perms
        .check_net_unix_socket(Path::new("/run/app/Control.sock"), None)
        .is_err()
    );

    // A case-variant spelling resolves to the same socket where the
    // filesystem is case-insensitive, so it must be denied there too. On
    // case-sensitive platforms it is a genuinely different path.
    let case_variant_result = perms
      .check_net_unix_socket(Path::new("/run/app/control.sock"), None)
      .is_err();
    if cfg!(any(target_os = "macos", windows)) {
      assert!(case_variant_result, "case variant must not bypass the deny");
    }

    // Allow matching remains exact because macOS also supports case-sensitive
    // volumes, where the case variant may name a different socket.
    let parser = TestPermissionDescriptorParser;
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(svec!["unix:/run/app/Control.sock"]),
        ..Default::default()
      },
    )
    .unwrap();
    let mut perms = PermissionsContainer::new(Arc::new(parser), perms);

    assert!(
      perms
        .check_net_unix_socket(Path::new("/run/app/Control.sock"), None)
        .is_ok()
    );
    assert!(
      perms
        .check_net_unix_socket(Path::new("/run/app/control.sock"), None)
        .is_err()
    );
    assert!(
      perms
        .check_net_unix_socket(Path::new("/run/app/other.sock"), None)
        .is_err()
    );
  }

  #[test]
  fn test_empty_descriptor_edge_cases() {
    let parser = TestPermissionDescriptorParser;

    // Some(vec![]) means "grant all" (global grant)
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.read.is_allow_all());

    // None means "no grant" (prompt mode)
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        ..Default::default()
      },
    )
    .unwrap();
    assert!(!perms.read.is_allow_all());
    let read_query = parser
      .parse_path_query(Cow::Owned(PathBuf::from("/foo")))
      .unwrap()
      .into_read();
    assert_eq!(perms.read.query(Some(&read_query)), PermissionState::Prompt);

    // Some(vec![]) for env means "grant all env"
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_env: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.env.is_allow_all());
    assert_eq!(perms.env.query(None), PermissionState::Granted);

    // Some(vec![]) for net means "grant all net"
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_net: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    assert!(perms.net.is_allow_all());
    assert_eq!(perms.net.query(None), PermissionState::Granted);
  }

  mod proptests {
    use std::cmp::Ordering;
    use std::net::Ipv4Addr;

    use proptest::prelude::*;

    use super::*;

    // -- Strategies --

    fn arb_host() -> impl Strategy<Value = Host> {
      prop_oneof![
        any::<[u8; 4]>().prop_map(|b| Host::Ip(IpAddr::V4(Ipv4Addr::new(
          b[0], b[1], b[2], b[3]
        )))),
        "[a-z]{1,5}(\\.[a-z]{1,5}){1,3}".prop_filter_map("valid fqdn", |s| {
          use std::str::FromStr;
          fqdn::FQDN::from_str(&s).ok().map(Host::Fqdn)
        }),
      ]
    }

    fn arb_port() -> impl Strategy<Value = Option<u32>> {
      prop_oneof![Just(None), (1u32..=65535).prop_map(Some),]
    }

    fn arb_net_descriptor() -> impl Strategy<Value = NetDescriptor> {
      (arb_host(), arb_port()).prop_map(|(h, p)| NetDescriptor(h, p))
    }

    fn arb_env_descriptor() -> impl Strategy<Value = EnvDescriptor> {
      prop_oneof![
        "[A-Z_]{1,10}"
          .prop_map(|s| EnvDescriptor::Name(EnvVarName::new(Cow::Owned(s)))),
        "[A-Z_]{1,10}".prop_map(|s| EnvDescriptor::PrefixPattern(
          EnvVarName::new(Cow::Owned(s))
        )),
      ]
    }

    fn arb_unary_perm_desc_net()
    -> impl Strategy<Value = UnaryPermissionDesc<NetDescriptor>> {
      (arb_net_descriptor(), 0..4u8).prop_map(|(desc, kind)| match kind {
        0 => UnaryPermissionDesc::Granted(desc),
        1 => UnaryPermissionDesc::FlagDenied(desc),
        2 => UnaryPermissionDesc::FlagIgnored(desc),
        _ => UnaryPermissionDesc::PromptDenied(desc),
      })
    }

    fn arb_unary_perm_desc_env()
    -> impl Strategy<Value = UnaryPermissionDesc<EnvDescriptor>> {
      (arb_env_descriptor(), 0..4u8).prop_map(|(desc, kind)| match kind {
        0 => UnaryPermissionDesc::Granted(desc),
        1 => UnaryPermissionDesc::FlagDenied(desc.clone()),
        2 => UnaryPermissionDesc::FlagIgnored(desc.clone()),
        _ => UnaryPermissionDesc::PromptDenied(desc.clone()),
      })
    }

    // -- 1. Descriptor ordering invariants --

    // Transitivity: if a <= b and b <= c then a <= c
    proptest! {
      #[test]
      fn net_descriptor_ord_transitivity(
        a in arb_unary_perm_desc_net(),
        b in arb_unary_perm_desc_net(),
        c in arb_unary_perm_desc_net(),
      ) {
        let ab = a.cmp(&b);
        let bc = b.cmp(&c);
        let ac = a.cmp(&c);
        if ab != Ordering::Greater && bc != Ordering::Greater {
          prop_assert_ne!(ac, Ordering::Greater,
            "transitivity violated: a={:?}, b={:?}, c={:?}", a, b, c);
        }
        if ab != Ordering::Less && bc != Ordering::Less {
          prop_assert_ne!(ac, Ordering::Less,
            "transitivity violated: a={:?}, b={:?}, c={:?}", a, b, c);
        }
      }

      #[test]
      fn env_descriptor_ord_transitivity(
        a in arb_unary_perm_desc_env(),
        b in arb_unary_perm_desc_env(),
        c in arb_unary_perm_desc_env(),
      ) {
        let ab = a.cmp(&b);
        let bc = b.cmp(&c);
        let ac = a.cmp(&c);
        if ab != Ordering::Greater && bc != Ordering::Greater {
          prop_assert_ne!(ac, Ordering::Greater,
            "transitivity violated: a={:?}, b={:?}, c={:?}", a, b, c);
        }
        if ab != Ordering::Less && bc != Ordering::Less {
          prop_assert_ne!(ac, Ordering::Less,
            "transitivity violated: a={:?}, b={:?}, c={:?}", a, b, c);
        }
      }

      // Antisymmetry: if a <= b and b <= a then a == b
      #[test]
      fn net_descriptor_ord_antisymmetry(
        a in arb_unary_perm_desc_net(),
        b in arb_unary_perm_desc_net(),
      ) {
        let ab = a.cmp(&b);
        let ba = b.cmp(&a);
        match (ab, ba) {
          (Ordering::Less, Ordering::Less) => {
            prop_assert!(false, "antisymmetry violated: a < b and b < a, a={:?}, b={:?}", a, b);
          }
          (Ordering::Greater, Ordering::Greater) => {
            prop_assert!(false, "antisymmetry violated: a > b and b > a, a={:?}, b={:?}", a, b);
          }
          (Ordering::Equal, other) => {
            prop_assert_eq!(other, Ordering::Equal,
              "antisymmetry violated: a == b but b != a, a={:?}, b={:?}", a, b);
          }
          (_, Ordering::Equal) => {
            prop_assert_eq!(ab, Ordering::Equal,
              "antisymmetry violated: b == a but a != b, a={:?}, b={:?}", a, b);
          }
          _ => {} // Less/Greater is fine
        }
      }

      // Reflexivity: a == a
      #[test]
      fn net_descriptor_ord_reflexivity(
        a in arb_unary_perm_desc_net(),
      ) {
        prop_assert_eq!(a.cmp(&a), Ordering::Equal,
          "reflexivity violated: a={:?}", a);
      }

      // Binary search correctness: after inserting into descriptors,
      // the vec remains sorted
      #[test]
      fn net_descriptors_remain_sorted_after_inserts(
        descs in prop::collection::vec(arb_unary_perm_desc_net(), 1..20),
      ) {
        let mut descriptors = UnaryPermissionDescriptors::<NetDescriptor>::default();
        for d in &descs {
          descriptors.insert(d.clone());
        }
        let inner = &descriptors.inner;
        for i in 1..inner.len() {
          prop_assert!(inner[i - 1] <= inner[i],
            "not sorted at index {}: {:?} > {:?}", i, inner[i-1], inner[i]);
        }
      }

      #[test]
      fn env_descriptors_remain_sorted_after_inserts(
        descs in prop::collection::vec(arb_unary_perm_desc_env(), 1..20),
      ) {
        let mut descriptors = UnaryPermissionDescriptors::<EnvDescriptor>::default();
        for d in &descs {
          descriptors.insert(d.clone());
        }
        let inner = &descriptors.inner;
        for i in 1..inner.len() {
          prop_assert!(inner[i - 1] <= inner[i],
            "not sorted at index {}: {:?} > {:?}", i, inner[i-1], inner[i]);
        }
      }
    }

    // -- 2. Allow/deny resolution consistency --
    // query_desc() should never return Granted when a matching FlagDenied
    // descriptor exists in the list.

    proptest! {
      #[test]
      fn net_query_never_granted_when_flag_denied(
        allow_descs in prop::collection::vec(arb_net_descriptor(), 0..5),
        deny_descs in prop::collection::vec(arb_net_descriptor(), 1..5),
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));

        let mut perm = UnaryPermission::<NetDescriptor>::default();
        for d in &allow_descs {
          perm.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }
        for d in &deny_descs {
          perm.descriptors.insert(UnaryPermissionDesc::FlagDenied(d.clone()));
        }

        // If the query matches any deny descriptor, the result must not be Granted
        let matches_any_deny = deny_descs.iter().any(|d| query.matches_deny(d));
        if matches_any_deny {
          let state = perm.query_desc(
            Some(&query),
            AllowPartial::TreatAsPartialGranted,
          );
          prop_assert_ne!(state, PermissionState::Granted,
            "query returned Granted despite matching FlagDenied: query={:?}, deny={:?}", query, deny_descs);
          prop_assert_ne!(state, PermissionState::GrantedPartial,
            "query returned GrantedPartial despite matching FlagDenied: query={:?}, deny={:?}", query, deny_descs);
        }
      }
    }

    // -- 3. Path containment symmetry --
    // For paths: matches_allow(allow) && stronger_than_deny(deny_at_same_path)
    // should be consistent with containment direction.

    proptest! {
      #[test]
      fn path_containment_properties(
        base_segments in prop::collection::vec("[a-z]{1,5}", 1..5),
        extra_segments in prop::collection::vec("[a-z]{1,5}", 0..3),
      ) {
        let parser = TestPermissionDescriptorParser;

        let base_path = format!("/{}", base_segments.join("/"));
        let child_path = if extra_segments.is_empty() {
          base_path.clone()
        } else {
          format!("{}/{}", base_path, extra_segments.join("/"))
        };

        let base_desc = parser.parse_read_descriptor(&base_path).unwrap();
        let child_allow_desc = parser.parse_read_descriptor(&child_path).unwrap();

        let child_query = parser.parse_path_query(
          Cow::Owned(PathBuf::from(&child_path)),
        ).unwrap().into_read();
        let base_query = parser.parse_path_query(
          Cow::Owned(PathBuf::from(&base_path)),
        ).unwrap().into_read();

        // A child path should match_allow on a base (parent) allow descriptor
        prop_assert!(child_query.matches_allow(&base_desc),
          "child {} should match_allow base {}", child_path, base_path);

        // A base path should be stronger_than_deny of a child deny
        prop_assert!(base_query.stronger_than_deny(&child_allow_desc),
          "base {} should be stronger_than_deny of child {}", base_path, child_path);

        // If child matches allow on base, then child matches deny on base too
        // (because matches_deny delegates to same containment check for paths)
        prop_assert!(child_query.matches_deny(&base_desc),
          "matches_deny should agree with matches_allow for paths");

        // overlaps_deny is same as stronger_than_deny for paths
        prop_assert_eq!(
          base_query.overlaps_deny(&child_allow_desc),
          base_query.stronger_than_deny(&child_allow_desc),
          "overlaps_deny should agree with stronger_than_deny for paths"
        );
      }
    }

    // -- 4. Child permission escalation --
    // Child processes should never obtain permissions that the parent's
    // check() method would deny.

    proptest! {
      #[test]
      fn child_net_permissions_cannot_escalate(
        parent_allow in prop::collection::vec(arb_net_descriptor(), 0..5),
        parent_deny in prop::collection::vec(arb_net_descriptor(), 0..3),
        child_request in prop::collection::vec(arb_net_descriptor(), 0..5),
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));
        let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
        prompt_value.set(false);

        // Build parent permissions
        let mut parent = UnaryPermission::<NetDescriptor>::default();
        for d in &parent_allow {
          parent.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }
        for d in &parent_deny {
          parent.descriptors.insert(UnaryPermissionDesc::FlagDenied(d.clone()));
        }

        // Try to create child permissions with the requested list
        let child_strs: Vec<String> = child_request.iter().map(|d| d.to_string()).collect();
        let child_result = parent.create_child_permissions(
          ChildUnaryPermissionArg::GrantedList(child_strs),
          |s| NetDescriptor::parse_for_list(s).map(Some),
        );

        if let Ok(child) = child_result {
          // For any query: if parent would deny, child must also deny
          let parent_state = parent.query_desc(
            Some(&query),
            AllowPartial::TreatAsDenied,
          );
          let child_state = child.query_desc(
            Some(&query),
            AllowPartial::TreatAsDenied,
          );

          if parent_state == PermissionState::Denied {
            prop_assert_ne!(child_state, PermissionState::Granted,
              "child escalated! query={:?}, parent_state={:?}, child_state={:?}",
              query, parent_state, child_state);
          }
        }
        // If child creation failed (Escalation), that's the correct behavior
      }

      #[test]
      fn child_inherit_preserves_denials(
        parent_allow in prop::collection::vec(arb_net_descriptor(), 0..3),
        parent_deny in prop::collection::vec(arb_net_descriptor(), 1..3),
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));

        let mut parent = UnaryPermission::<NetDescriptor>::default();
        for d in &parent_allow {
          parent.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }
        for d in &parent_deny {
          parent.descriptors.insert(UnaryPermissionDesc::FlagDenied(d.clone()));
        }

        let child = parent.create_child_permissions(
          ChildUnaryPermissionArg::Inherit,
          |s: &str| NetDescriptor::parse_for_list(s).map(Some),
        ).unwrap();

        // Inherited child should have identical query results
        let parent_state = parent.query_desc(Some(&query), AllowPartial::TreatAsDenied);
        let child_state = child.query_desc(Some(&query), AllowPartial::TreatAsDenied);
        prop_assert_eq!(parent_state, child_state,
          "inherited child diverged from parent: query={:?}", query);
      }
    }

    // -- 5. Net descriptor round-trip --
    // Parsing display_name() back through parse should yield an equivalent
    // descriptor.

    proptest! {
      #[test]
      fn net_descriptor_display_roundtrip(
        desc in arb_net_descriptor(),
      ) {
        let display = desc.display_name().to_string();
        // parse_for_list supports wildcards (superset of parse_for_query)
        if let Ok(parsed) = NetDescriptor::parse_for_list(&display) {
          prop_assert_eq!(&parsed, &desc,
            "round-trip failed: display={:?}, original={:?}, parsed={:?}",
            display, desc, parsed);
        }
        // If parsing fails, skip (some edge cases with subnet display may differ)
      }

      // Also test with port
      #[test]
      fn net_descriptor_display_roundtrip_with_port(
        host in arb_host(),
        port in 1u32..=65535,
      ) {
        let desc = NetDescriptor(host, Some(port));
        let display = desc.display_name().to_string();
        if let Ok(parsed) = NetDescriptor::parse_for_list(&display) {
          prop_assert_eq!(&parsed, &desc,
            "round-trip with port failed: display={:?}", display);
        }
      }
    }

    // -- 6. Global flag_denied overrides granted descriptors --

    proptest! {
      #[test]
      fn global_deny_overrides_all_grants_net(
        allow_descs in prop::collection::vec(arb_net_descriptor(), 1..5),
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));

        let mut perm = UnaryPermission::<NetDescriptor> {
          flag_denied_global: true,
          ..Default::default()
        };
        for d in &allow_descs {
          perm.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }

        let state = perm.query_desc(Some(&query), AllowPartial::TreatAsDenied);
        prop_assert_eq!(state, PermissionState::Denied,
          "flag_denied_global should deny everything: query={:?}", query);

        // Also check global query (None)
        let state_global = perm.query_desc(None, AllowPartial::TreatAsDenied);
        prop_assert_eq!(state_global, PermissionState::Denied,
          "flag_denied_global should deny global query too");
      }

      #[test]
      fn global_deny_overrides_granted_global_net(
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));

        let perm = UnaryPermission::<NetDescriptor> {
          granted_global: true,
          flag_denied_global: true,
          ..Default::default()
        };

        let state = perm.query_desc(Some(&query), AllowPartial::TreatAsDenied);
        prop_assert_eq!(state, PermissionState::Denied,
          "flag_denied_global should override granted_global: query={:?}", query);
      }
    }

    // -- 7. Revoke consistency --
    // After revoke_desc(), query_desc() should never return Granted for
    // the revoked descriptor.

    proptest! {
      #[test]
      fn revoke_prevents_granted_net(
        allow_descs in prop::collection::vec(arb_net_descriptor(), 1..5),
        revoke_idx in 0usize..5,
      ) {
        set_prompter(Box::new(TestPrompter));

        let mut perm = UnaryPermission::<NetDescriptor>::default();
        for d in &allow_descs {
          perm.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }

        let idx = revoke_idx % allow_descs.len();
        let to_revoke = &allow_descs[idx];

        perm.revoke_desc(Some(to_revoke));

        // After revoking, the descriptor should not be Granted
        let state = perm.query_desc(
          Some(to_revoke),
          AllowPartial::TreatAsDenied,
        );
        prop_assert_ne!(state, PermissionState::Granted,
          "revoked descriptor still Granted: {:?}", to_revoke);
      }

      #[test]
      fn revoke_global_clears_all_grants_net(
        allow_descs in prop::collection::vec(arb_net_descriptor(), 1..5),
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));

        let mut perm = UnaryPermission::<NetDescriptor> {
          granted_global: true,
          ..Default::default()
        };
        for d in &allow_descs {
          perm.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }

        // Revoke global
        perm.revoke_desc(None);

        prop_assert!(!perm.granted_global,
          "granted_global should be false after global revoke");

        // No descriptor should be Granted anymore (should be Prompt)
        let state = perm.query_desc(Some(&query), AllowPartial::TreatAsDenied);
        prop_assert_ne!(state, PermissionState::Granted,
          "query still Granted after global revoke: {:?}", query);
      }
    }

    // -- 8. Idempotent insert --
    // Inserting the same descriptor twice should not change the vec length.

    proptest! {
      #[test]
      fn idempotent_insert_net(
        desc in arb_unary_perm_desc_net(),
      ) {
        let mut descriptors = UnaryPermissionDescriptors::<NetDescriptor>::default();
        descriptors.insert(desc.clone());
        let len_after_first = descriptors.inner.len();

        descriptors.insert(desc.clone());
        let len_after_second = descriptors.inner.len();

        prop_assert_eq!(len_after_first, len_after_second,
          "duplicate insert changed vec length: desc={:?}", desc);
      }

      #[test]
      fn idempotent_insert_env(
        desc in arb_unary_perm_desc_env(),
      ) {
        let mut descriptors = UnaryPermissionDescriptors::<EnvDescriptor>::default();
        descriptors.insert(desc.clone());
        let len_after_first = descriptors.inner.len();

        descriptors.insert(desc.clone());
        let len_after_second = descriptors.inner.len();

        prop_assert_eq!(len_after_first, len_after_second,
          "duplicate insert changed vec length: desc={:?}", desc);
      }
    }

    // -- 9. Net matches_allow reflexivity --
    // Any NetDescriptor should matches_allow itself.

    proptest! {
      #[test]
      fn net_matches_allow_reflexive(
        desc in arb_net_descriptor(),
      ) {
        prop_assert!(desc.matches_allow(&desc),
          "descriptor should match its own allow: {:?}", desc);
      }

      #[test]
      fn net_matches_deny_reflexive(
        desc in arb_net_descriptor(),
      ) {
        prop_assert!(desc.matches_deny(&desc),
          "descriptor should match its own deny: {:?}", desc);
      }

      #[test]
      fn net_stronger_than_deny_reflexive(
        desc in arb_net_descriptor(),
      ) {
        prop_assert!(desc.stronger_than_deny(&desc),
          "descriptor should be stronger_than_deny of itself: {:?}", desc);
      }
    }

    // -- 10. Child NotGranted has no grants --
    // A child created with NotGranted should never return Granted.

    proptest! {
      #[test]
      fn child_not_granted_denies_everything_net(
        parent_allow in prop::collection::vec(arb_net_descriptor(), 1..5),
        query in arb_net_descriptor(),
      ) {
        set_prompter(Box::new(TestPrompter));
        let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
        prompt_value.set(false);

        let mut parent = UnaryPermission::<NetDescriptor>::default();
        for d in &parent_allow {
          parent.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }

        let child = parent.create_child_permissions(
          ChildUnaryPermissionArg::NotGranted,
          |s: &str| NetDescriptor::parse_for_list(s).map(Some),
        ).unwrap();

        let state = child.query_desc(Some(&query), AllowPartial::TreatAsDenied);
        prop_assert_ne!(state, PermissionState::Granted,
          "NotGranted child returned Granted: query={:?}", query);
        prop_assert_ne!(state, PermissionState::GrantedPartial,
          "NotGranted child returned GrantedPartial: query={:?}", query);
      }

      #[test]
      fn child_not_granted_global_not_granted_net(
        parent_allow in prop::collection::vec(arb_net_descriptor(), 0..3),
      ) {
        set_prompter(Box::new(TestPrompter));
        let prompt_value = PERMISSION_PROMPT_STUB_VALUE_SETTER.lock();
        prompt_value.set(false);

        let mut parent = UnaryPermission::<NetDescriptor> {
          granted_global: true,
          ..Default::default()
        };
        for d in &parent_allow {
          parent.descriptors.insert(UnaryPermissionDesc::Granted(d.clone()));
        }

        let child = parent.create_child_permissions(
          ChildUnaryPermissionArg::NotGranted,
          |s: &str| NetDescriptor::parse_for_list(s).map(Some),
        ).unwrap();

        prop_assert!(!child.granted_global,
          "NotGranted child should not have granted_global");

        let state = child.query_desc(None, AllowPartial::TreatAsDenied);
        prop_assert_ne!(state, PermissionState::Granted,
          "NotGranted child global query returned Granted");
      }
    }
  }

  #[test]
  fn localhost_subdomains() {
    for host in [
      "app.localhost",
      "a.b.localhost",
      "App.LocalHost",
      "x.localhost.",
    ] {
      assert!(is_localhost_subdomain(host), "{host}");
    }
    for host in [
      "localhost",
      "localhost.",
      ".localhost",
      "localhost.com",
      "notlocalhost",
      "example.com",
    ] {
      assert!(!is_localhost_subdomain(host), "{host}");
    }
  }

  /// A file system whose `canonicalize` answers `answers[0]` first and
  /// `answers[1]` after: a symlink swapped between two resolutions.
  #[derive(Debug, Clone)]
  struct FlipSys {
    answers: [PathBuf; 2],
    calls: Arc<std::sync::atomic::AtomicUsize>,
  }

  impl sys_traits::BaseFsCanonicalize for FlipSys {
    fn base_fs_canonicalize(&self, _path: &Path) -> std::io::Result<PathBuf> {
      let call = self
        .calls
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        .min(1);
      Ok(self.answers[call].clone())
    }
  }

  /// [`TestPermissionDescriptorParser`], but resolving special-file paths
  /// (the path an open gets) with a [`FlipSys`].
  #[derive(Debug)]
  struct FlipParser(FlipSys);

  impl PermissionDescriptorParser for FlipParser {
    fn parse_read_descriptor(
      &self,
      text: &str,
    ) -> Result<ReadDescriptor, PathResolveError> {
      TestPermissionDescriptorParser.parse_read_descriptor(text)
    }

    fn parse_write_descriptor(
      &self,
      text: &str,
    ) -> Result<WriteDescriptor, PathResolveError> {
      TestPermissionDescriptorParser.parse_write_descriptor(text)
    }

    fn parse_net_descriptor(
      &self,
      text: &str,
    ) -> Result<NetDescriptor, NetDescriptorParseError> {
      TestPermissionDescriptorParser.parse_net_descriptor(text)
    }

    fn parse_import_descriptor(
      &self,
      text: &str,
    ) -> Result<ImportDescriptor, NetDescriptorParseError> {
      TestPermissionDescriptorParser.parse_import_descriptor(text)
    }

    fn parse_env_descriptor(
      &self,
      text: &str,
    ) -> Result<EnvDescriptor, EnvDescriptorParseError> {
      TestPermissionDescriptorParser.parse_env_descriptor(text)
    }

    fn parse_sys_descriptor(
      &self,
      text: &str,
    ) -> Result<SysDescriptor, SysDescriptorParseError> {
      TestPermissionDescriptorParser.parse_sys_descriptor(text)
    }

    fn parse_allow_run_descriptor(
      &self,
      text: &str,
    ) -> Result<AllowRunDescriptorParseResult, RunDescriptorParseError> {
      TestPermissionDescriptorParser.parse_allow_run_descriptor(text)
    }

    fn parse_deny_run_descriptor(
      &self,
      text: &str,
    ) -> Result<DenyRunDescriptor, PathResolveError> {
      TestPermissionDescriptorParser.parse_deny_run_descriptor(text)
    }

    fn parse_ffi_descriptor(
      &self,
      text: &str,
    ) -> Result<FfiDescriptor, PathResolveError> {
      TestPermissionDescriptorParser.parse_ffi_descriptor(text)
    }

    fn parse_path_query<'a>(
      &self,
      path: Cow<'a, Path>,
    ) -> Result<PathQueryDescriptor<'a>, PathResolveError> {
      TestPermissionDescriptorParser.parse_path_query(path)
    }

    fn parse_special_file_descriptor<'a>(
      &self,
      path: PathQueryDescriptor<'a>,
    ) -> Result<SpecialFilePathQueryDescriptor<'a>, PathResolveError> {
      SpecialFilePathQueryDescriptor::parse(&self.0, path)
    }

    fn parse_net_query(
      &self,
      text: &str,
    ) -> Result<NetDescriptor, NetDescriptorParseError> {
      TestPermissionDescriptorParser.parse_net_query(text)
    }

    fn parse_run_query<'a>(
      &self,
      requested: &'a str,
    ) -> Result<RunQueryDescriptor<'a>, RunDescriptorParseError> {
      TestPermissionDescriptorParser.parse_run_query(requested)
    }
  }

  fn flip_container(
    options: PermissionsOptions,
    sys: &FlipSys,
  ) -> PermissionsContainer {
    let parser = FlipParser(sys.clone());
    let permissions = Permissions::from_options(&parser, &options).unwrap();
    PermissionsContainer::new(Arc::new(parser), permissions)
  }

  fn flip_sys(first: &str, then: &str) -> FlipSys {
    FlipSys {
      answers: [PathBuf::from(first), PathBuf::from(then)],
      calls: Default::default(),
    }
  }

  /// `path` (absolute, `/`-separated) on the platform's root: deny rules
  /// also match their resolved form, which on Windows has a drive letter.
  fn root_path(path: &str) -> String {
    if cfg!(windows) {
      format!("C:{}", path.replace('/', "\\"))
    } else {
      path.to_string()
    }
  }

  fn open_read(
    perms: &PermissionsContainer,
    path: &str,
  ) -> Result<PathBuf, PermissionCheckError> {
    perms
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        OpenAccessKind::Read,
        Some("test"),
      )
      .map(|checked| checked.path.path.into_owned())
  }

  #[test]
  fn check_open_returns_the_path_it_matched_deny_rules_against() {
    let options = PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(svec![root_path("/w1/secret")]),
      ..Default::default()
    };
    // `/w1/a` is a symlink to the denied folder when the path is resolved
    // first, then a plain folder: the open must not get the denied path.
    let sys = flip_sys(&root_path("/w1/secret/f"), &root_path("/w1/real/f"));
    let result = open_read(
      &flip_container(options.clone(), &sys),
      &root_path("/w1/a/f"),
    );
    assert!(
      matches!(result, Err(PermissionCheckError::PermissionDenied(_))),
      "{result:?}"
    );

    // The other way round, the open gets the path that was checked, and the
    // path is resolved once.
    let sys = flip_sys(&root_path("/w1/real/f"), &root_path("/w1/secret/f"));
    let result =
      open_read(&flip_container(options, &sys), &root_path("/w1/a/f"));
    assert_eq!(result.unwrap(), PathBuf::from(root_path("/w1/real/f")));
    assert_eq!(sys.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
  }

  /// On a labelled thread the labelled-write guard resolves a write's path
  /// on its own, before the permission check resolves it for the
  /// operation. A folder swapped for a symlink in between must not take the
  /// write past the guard: it is checked again where the check resolved
  /// the path.
  #[cfg(unix)]
  #[test]
  fn labelled_write_guard_checks_where_the_check_resolved() {
    // Nothing under /w1 exists, so the guard keeps the path as written,
    // inside the sandbox's own folder; the check's resolution answers the
    // app's folder, as if `/w1/own/x` had become a symlink to it since.
    let label = ThreadLabel::Sandbox("flip-mine".to_string());
    set_labelled_write_guard(LabelledWriteGuard {
      own_folders: vec![(label.clone(), vec![PathBuf::from("/w1/own")])],
      ..Default::default()
    });
    let sys = flip_sys("/w1/app/src/gen.ts", "/w1/app/src/gen.ts");
    let perms = flip_container(
      PermissionsOptions {
        allow_write: Some(vec![]),
        ..Default::default()
      },
      &sys,
    );
    set_thread_label(Some(label));
    let result = perms.check_open(
      Cow::Borrowed(Path::new("/w1/own/x/gen.ts")),
      OpenAccessKind::Write,
      Some("test"),
    );
    set_thread_label(None);
    set_labelled_write_guard(LabelledWriteGuard::default());
    let err = result.expect_err("the write was allowed");
    assert!(err.to_string().contains("load as code"), "{err}");
  }

  /// On a labelled thread a grant also has to hold the path where it
  /// really is. For an op on a path's last component itself (remove,
  /// rename, mkdir…) that is where the link lives, so a grant naming a link
  /// covers the link itself, and a link in a granted folder can be removed
  /// wherever it points; what the link leads to is judged as before.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn labelled_leaf_ops_are_judged_where_a_link_lives() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(dir.join("store")).unwrap();
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("store", dir.join("linked")).unwrap();
    std::os::unix::fs::symlink("../elsewhere", dir.join("out").join("l"))
      .unwrap();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let grant = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(vec![grant("linked"), grant("out")]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), permissions);
    let check = |parts: &[&str], kind| {
      let path = parts.iter().fold(dir.clone(), |path, part| path.join(part));
      perms
        .check_open(Cow::Owned(path), kind, Some("test"))
        .is_ok()
    };
    let leaf = OpenAccessKind::WriteNoFollowLeaf;
    let write = OpenAccessKind::Write;
    set_thread_label(Some(ThreadLabel::Sandbox("leaf-grant".to_string())));
    let results = [
      check(&["linked"], leaf),
      check(&["linked", "x"], leaf),
      check(&["linked", "x"], write),
      check(&["out", "l"], leaf),
      check(&["out", "l"], write),
      check(&["store", "x"], leaf),
    ];
    set_thread_label(None);
    assert_eq!(results, [true, true, true, true, false, false]);
  }

  /// A sandbox's grant is judged by one walk of its links: the `..` in
  /// them and where it leads. One re-pointed between its resolution and
  /// its walk (here from a link climbing out of the grants to a clean one
  /// into them) leads elsewhere than it resolved, and gives nothing. A
  /// chain longer than 40 links gives nothing either.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_grant_re_pointed_between_its_resolution_and_its_walk_gives_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    for folder in ["out/a", "elsewhere"] {
      std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("out/f"), "in").unwrap();
    std::fs::write(dir.join("elsewhere/f"), "outside").unwrap();
    let linked = dir.join("linked");
    std::os::unix::fs::symlink(dir.join("out/a/../../elsewhere/f"), &linked)
      .unwrap();
    // `long` -> `l1` -> ... -> `l41` -> `out/f`.
    std::os::unix::fs::symlink(dir.join("out/f"), dir.join("l41")).unwrap();
    for n in (0..41).rev() {
      let at = if n == 0 {
        "long".to_string()
      } else {
        format!("l{n}")
      };
      std::os::unix::fs::symlink(format!("l{}", n + 1), dir.join(at)).unwrap();
    }
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let grant = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(vec![grant("linked"), grant("long"), grant("out")]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), permissions);
    let write = |name: &str| {
      perms
        .check_open(Cow::Owned(dir.join(name)), OpenAccessKind::Write, None)
        .is_ok()
    };
    let flipped = linked.clone();
    let clean = dir.join("out/f");
    set_between_grant_resolutions(
      linked.clone(),
      Box::new(move || {
        std::fs::remove_file(&flipped).unwrap();
        std::os::unix::fs::symlink(&clean, &flipped).unwrap();
      }),
    );
    set_thread_label(Some(ThreadLabel::Sandbox("grant-walk".to_string())));
    let results = [write("linked"), write("linked"), write("long")];
    set_thread_label(None);
    assert_eq!(results, [false, true, false]);
    // Past 40 links the walk gives up refusing, whatever the OS allows.
    assert_eq!(walk_grant(&dir.join("long")), GrantWalk::Climbs(None));
    assert_eq!(
      walk_grant(&dir.join("l2")),
      GrantWalk::Leads {
        resolved: dir.join("out/f"),
        rest: PathBuf::new(),
      }
    );
  }

  /// A grant's walk keeps the part it followed (holding no link) apart
  /// from the rest it couldn't follow, as written: past a dangling link
  /// the rest starts with that link, which nothing may resolve again (on
  /// Windows the followed part is resolved once more; see `walked_form`).
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn a_grant_walk_keeps_what_it_couldnt_follow_apart() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(dir.join("out")).unwrap();
    std::os::unix::fs::symlink("missing", dir.join("out/dl")).unwrap();
    std::os::unix::fs::symlink("../out", dir.join("up")).unwrap();
    assert_eq!(
      walk_grant(&dir.join("out/dl/x")),
      GrantWalk::Leads {
        resolved: dir.join("out"),
        rest: PathBuf::from("dl/x"),
      }
    );
    assert_eq!(
      walked_form(&dir.join("out"), Path::new("dl/x")),
      Some(comparison_path(&dir.join("out/dl/x")))
    );
    assert_eq!(
      walked_form(&dir.join("out"), Path::new("")),
      Some(comparison_path(&dir.join("out")))
    );
    assert!(matches!(
      walk_grant(&dir.join("up/x")),
      GrantWalk::Climbs(Some(_))
    ));
  }

  /// Windows: makes `link` a junction to the folder `target` (`mklink /J`:
  /// std has no call for one).
  #[cfg(windows)]
  fn make_junction(target: &Path, link: &Path) {
    let status = std::process::Command::new("cmd")
      .args(["/C", "mklink", "/J"])
      .arg(link)
      .arg(target)
      .stdout(std::process::Stdio::null())
      .status()
      .unwrap();
    assert!(status.success(), "mklink /J {}", link.display());
  }

  /// Windows: a sandbox's grant through a junction is judged by one walk,
  /// as on Unix: a junction is a symlink to a folder there. The walk's end
  /// is compared with the grant's resolution as `canonicalize` spells it,
  /// so the grant holds however it is written (letter case; a short 8.3
  /// name, where the volume makes them), but one re-pointed between its
  /// resolution and its walk gives nothing. A folder holding a junction
  /// can't be moved (a link to a folder).
  #[cfg(windows)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn windows_a_grant_through_a_junction_is_judged_by_its_walk() {
    let temp = tempfile::tempdir().unwrap();
    let dir = dunce::simplified(&std::fs::canonicalize(temp.path()).unwrap())
      .to_path_buf();
    for folder in ["out", "elsewhere", "box"] {
      std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("out").join("f"), "in").unwrap();
    std::fs::write(dir.join("elsewhere").join("f"), "outside").unwrap();
    make_junction(&dir.join("out"), &dir.join("linked"));
    make_junction(&dir.join("elsewhere"), &dir.join("flip"));
    make_junction(&dir.join("out"), &dir.join("box").join("j"));
    let short = short_name(&dir);
    let upper = PathBuf::from(dir.to_string_lossy().to_ascii_uppercase());
    let mut grants = vec![dir.join("linked"), dir.join("flip")];
    if let Some(short) = &short {
      grants.extend([short.join("linked"), short.join("out")]);
    }
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write: Some(
          grants
            .iter()
            .map(|grant| grant.to_string_lossy().into_owned())
            .collect(),
        ),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), permissions);
    let write = |path: PathBuf| {
      perms
        .check_open(Cow::Owned(path), OpenAccessKind::Write, None)
        .is_ok()
    };
    let flipped = dir.join("flip");
    let clean = dir.join("out");
    set_between_grant_resolutions(
      flipped.clone(),
      Box::new(move || {
        std::fs::remove_dir(&flipped).unwrap();
        make_junction(&clean, &flipped);
      }),
    );
    let label = ThreadLabel::Sandbox("grant-walk-windows".to_string());
    set_thread_label(Some(label.clone()));
    let results = [
      write(dir.join("flip").join("f")),
      write(dir.join("flip").join("f")),
      write(dir.join("linked").join("f")),
      write(upper.join("LINKED").join("F")),
      short.as_ref().is_none_or(|short| {
        write(short.join("linked").join("f"))
          && write(short.join("out").join("f"))
      }),
    ];
    let moved =
      check_labelled_rename(Some(&label), &dir.join("box"), &dir.join("box2"));
    set_thread_label(None);
    assert_eq!(results, [false, true, true, true, true]);
    let err = moved.expect_err("moved a folder holding a junction");
    assert!(err.to_string().contains("box"), "{err}");
    let GrantWalk::Leads { resolved, rest } =
      walk_grant(&dir.join("linked").join("f"))
    else {
      panic!("the walk refused a junction");
    };
    assert_eq!(dunce::simplified(&resolved), dir.join("out").join("f"));
    assert_eq!(rest, PathBuf::new());
  }

  /// Windows: `path` spelt with short (8.3) names, where that differs from
  /// how it is written (the volume makes them).
  #[cfg(windows)]
  fn short_name(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let wide = path
      .as_os_str()
      .encode_wide()
      .chain([0])
      .collect::<Vec<u16>>();
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated and `buf` writable for its length.
    let len = unsafe {
      GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
    } as usize;
    let short = (len > 0 && len < buf.len())
      .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])))
      .filter(|short| short != path);
    if short.is_none() {
      #[allow(clippy::print_stderr, reason = "shows in CI whether it ran")]
      {
        eprintln!("skipping the short-name cases: no 8.3 names on this volume");
      }
    }
    short
  }

  #[test]
  fn app_rules_match_the_path_a_sandbox_check_resolved() {
    let sys = flip_sys(&root_path("/w1/secret/f"), &root_path("/w1/real/f"));
    let app = flip_container(
      PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec![root_path("/w1/secret")]),
        ..Default::default()
      },
      &sys,
    );
    let sandbox = flip_container(
      PermissionsOptions {
        allow_read: Some(vec![]),
        ..Default::default()
      },
      &sys,
    )
    .chained_to(AppPermissions::new(app));
    let result = open_read(&sandbox, &root_path("/w1/a/f"));
    assert!(
      matches!(result, Err(PermissionCheckError::PermissionDenied(_))),
      "{result:?}"
    );
    assert_eq!(sys.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
  }

  #[test]
  fn all_granted_sandbox_gets_the_path_the_app_resolved() {
    let sys = flip_sys(&root_path("/w1/real/f"), &root_path("/w1/secret/f"));
    let app = flip_container(
      PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(svec![root_path("/w1/secret")]),
        ..Default::default()
      },
      &sys,
    );
    let sandbox = PermissionsContainer::new(
      Arc::new(FlipParser(sys.clone())),
      Permissions::allow_all(),
    )
    .chained_to(AppPermissions::new(app));
    // The op gets the path the app's rules matched, not the path as
    // written (which it would resolve again).
    let result = open_read(&sandbox, &root_path("/w1/a/f"));
    assert_eq!(result.unwrap(), PathBuf::from(root_path("/w1/real/f")));
    assert_eq!(sys.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
  }

  fn check_leaf(
    perms: &PermissionsContainer,
    path: &str,
  ) -> Result<(PathBuf, bool), PermissionCheckError> {
    perms
      .check_open(
        Cow::Owned(PathBuf::from(path)),
        OpenAccessKind::ReadNoFollowLeaf,
        Some("test"),
      )
      .map(|checked| (checked.path.path.to_path_buf(), checked.canonicalized))
  }

  /// lstat and readLink act on a path's last component in the folder
  /// holding it: that folder is resolved once, and deny rules match the
  /// path the operation gets, as for a read that follows symlinks.
  #[test]
  fn no_follow_leaf_check_returns_the_path_it_matched_deny_rules_against() {
    let options = PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(svec![root_path("/w1/secret")]),
      ..Default::default()
    };
    // `/w1/a` is a symlink to the denied folder when the folder is resolved
    // first, then a plain folder.
    let sys = flip_sys(&root_path("/w1/secret"), &root_path("/w1/real"));
    let result = check_leaf(
      &flip_container(options.clone(), &sys),
      &root_path("/w1/a/l"),
    );
    assert!(
      matches!(result, Err(PermissionCheckError::PermissionDenied(_))),
      "{result:?}"
    );

    let sys = flip_sys(&root_path("/w1/real"), &root_path("/w1/secret"));
    let result =
      check_leaf(&flip_container(options, &sys), &root_path("/w1/a/l"));
    assert_eq!(
      result.unwrap(),
      (PathBuf::from(root_path("/w1/real/l")), true)
    );
    assert_eq!(sys.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
  }

  /// The last component isn't followed: a symlink there is the path the
  /// operation gets, in its folder's real place.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn no_follow_leaf_check_resolves_only_the_folder() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir(dir.join("real")).unwrap();
    std::os::unix::fs::symlink("real", dir.join("link")).unwrap();
    std::os::unix::fs::symlink("/elsewhere", dir.join("real").join("l"))
      .unwrap();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), permissions);
    let asked = dir.join("link").join("l");
    let result = check_leaf(&perms, &asked.to_string_lossy());
    assert_eq!(result.unwrap(), (dir.join("real").join("l"), true));
  }

  /// The ops that change a path's last component itself (mkdir, remove,
  /// rename, link…) resolve its folder once, as lstat does, and deny rules
  /// match the path the operation gets.
  #[test]
  fn write_leaf_checks_return_the_path_they_matched_deny_rules_against() {
    for kind in [
      OpenAccessKind::WriteNoFollowLeaf,
      OpenAccessKind::ReadWriteNoFollowLeaf,
    ] {
      let options = PermissionsOptions {
        allow_read: Some(vec![]),
        allow_write: Some(vec![]),
        deny_write: Some(svec![root_path("/w1/secret")]),
        ..Default::default()
      };
      let check = |sys: &FlipSys| {
        flip_container(options.clone(), sys)
          .check_open(
            Cow::Owned(PathBuf::from(root_path("/w1/a/l"))),
            kind,
            Some("test"),
          )
          .map(|checked| {
            (checked.path.path.to_path_buf(), checked.canonicalized)
          })
      };
      let sys = flip_sys(&root_path("/w1/secret"), &root_path("/w1/real"));
      let result = check(&sys);
      assert!(
        matches!(result, Err(PermissionCheckError::PermissionDenied(_))),
        "{kind:?}: {result:?}"
      );
      let sys = flip_sys(&root_path("/w1/real"), &root_path("/w1/secret"));
      assert_eq!(
        check(&sys).unwrap(),
        (PathBuf::from(root_path("/w1/real/l")), true),
        "{kind:?}"
      );
      assert_eq!(sys.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
  }

  /// A strict check (a recursive remove, a rename) is denied by a denied
  /// path inside the path, where the plain one isn't, matched against the
  /// path the operation gets (reached here through an aliased folder), and
  /// a blind one names the path as asked for.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn strict_checks_see_what_is_inside_the_path_the_op_gets() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(dir.join("real").join("d").join("secret")).unwrap();
    std::os::unix::fs::symlink("real", dir.join("alias")).unwrap();
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        allow_write: Some(vec![]),
        deny_write: Some(vec![
          dir.join("real/d/secret").to_string_lossy().into_owned(),
        ]),
        ..Default::default()
      },
    )
    .unwrap();
    let perms = PermissionsContainer::new(Arc::new(parser), permissions);
    let asked = dir.join("alias").join("d");
    let kind = OpenAccessKind::WriteNoFollowLeaf;
    let checked = perms.check_open(Cow::Borrowed(&asked), kind, None).unwrap();
    assert_eq!(&*checked, dir.join("real").join("d"));
    assert!(checked.canonicalized());
    perms
      .check_open_strict(Cow::Borrowed(&asked), kind, None)
      .unwrap_err();
    let err = perms
      .check_open_strict_blind(
        Cow::Borrowed(&dir.join("real").join("d")),
        kind,
        "asked",
        None,
      )
      .unwrap_err();
    assert!(err.to_string().contains("<asked>"), "{err}");
    let other = dir.join("alias").join("other");
    let checked = perms
      .check_open_strict(Cow::Borrowed(&other), kind, None)
      .unwrap();
    assert_eq!(&*checked, dir.join("real").join("other"));
  }

  /// A deny rule on `link`, as `--deny-read` gives it, and a container
  /// with that rule and read access otherwise.
  #[cfg(unix)]
  fn deny_read_link(link: &Path) -> (PathDescriptor, PermissionsContainer) {
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let rule = parser
      .parse_read_descriptor(&link.to_string_lossy())
      .unwrap()
      .0
      .with_real_at_start();
    let permissions = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_read: Some(vec![]),
        deny_read: Some(vec![link.to_string_lossy().into_owned()]),
        ..Default::default()
      },
    )
    .unwrap();
    (
      rule,
      PermissionsContainer::new(Arc::new(parser), permissions),
    )
  }

  #[cfg(unix)]
  fn query_denied(rule: &PathDescriptor, path: &Path) -> bool {
    PathQueryDescriptor::new_known_absolute(Cow::Borrowed(path))
      .is_within_deny(rule)
  }

  #[cfg(unix)]
  fn opens(perms: &PermissionsContainer, path: &Path) -> bool {
    open_read(perms, &path.to_string_lossy()).is_ok()
  }

  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn deny_rule_naming_a_symlink_survives_the_link_changing() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    let secret = dir.join("secret");
    let other = dir.join("other");
    let link = dir.join("link");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink(&secret, &link).unwrap();
    let (rule, perms) = deny_read_link(&link);

    // Deleting the link doesn't make its target readable.
    std::fs::remove_file(&link).unwrap();
    assert!(query_denied(&rule, &secret.join("f")));
    assert!(!opens(&perms, &secret.join("f")));
    assert!(opens(&perms, &other.join("f")));

    // Nor does pointing it elsewhere; where it points now is denied too.
    std::os::unix::fs::symlink(&other, &link).unwrap();
    assert!(query_denied(&rule, &secret.join("f")));
    assert!(query_denied(&rule, &other.join("f")));
    assert!(!opens(&perms, &secret.join("f")));
    assert!(!opens(&perms, &other.join("f")));
    assert!(opens(&perms, &dir.join("elsewhere")));
  }

  /// `dir/link` -> `../secret/t`, and `alias` -> `dir`, under a fresh
  /// folder (returned resolved, with its temp dir to keep).
  #[cfg(unix)]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn aliased_link() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir(dir.join("secret")).unwrap();
    std::fs::write(dir.join("secret").join("t"), "secret").unwrap();
    std::fs::create_dir(dir.join("dir")).unwrap();
    std::os::unix::fs::symlink("../secret/t", dir.join("dir").join("link"))
      .unwrap();
    std::os::unix::fs::symlink("dir", dir.join("alias")).unwrap();
    (temp, dir)
  }

  #[cfg(unix)]
  fn leaf_readable(perms: &PermissionsContainer, path: &Path) -> bool {
    check_leaf(perms, &path.to_string_lossy()).is_ok()
  }

  /// lstat and readLink act on a link where it lives: a rule naming the
  /// link covers it reached through an alias of its folder, as it covers
  /// it as written.
  #[cfg(unix)]
  #[test]
  fn deny_rule_naming_a_link_covers_it_through_an_aliased_folder() {
    let (_temp, dir) = aliased_link();
    let (_, perms) = deny_read_link(&dir.join("dir").join("link"));
    assert!(!leaf_readable(&perms, &dir.join("dir").join("link")));
    assert!(!leaf_readable(&perms, &dir.join("alias").join("link")));
  }

  /// A rule written through an alias of the link's folder covers the link
  /// reached through its real folder.
  #[cfg(unix)]
  #[test]
  fn deny_rule_written_through_an_aliased_folder_covers_the_link() {
    let (_temp, dir) = aliased_link();
    let (_, perms) = deny_read_link(&dir.join("alias").join("link"));
    assert!(!leaf_readable(&perms, &dir.join("dir").join("link")));
    assert!(!leaf_readable(&perms, &dir.join("alias").join("link")));
  }

  /// A rule written through an alias that points elsewhere since covers
  /// the link of that name where the alias points now; another name there
  /// stays readable.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn deny_rule_written_through_a_retargeted_alias_covers_the_link_now() {
    let (_temp, dir) = aliased_link();
    let (_, perms) = deny_read_link(&dir.join("alias").join("link"));
    std::fs::create_dir(dir.join("dir2")).unwrap();
    for name in ["link", "other"] {
      std::os::unix::fs::symlink("../secret/t", dir.join("dir2").join(name))
        .unwrap();
    }
    std::fs::remove_file(dir.join("alias")).unwrap();
    std::os::unix::fs::symlink("dir2", dir.join("alias")).unwrap();
    assert!(!leaf_readable(&perms, &dir.join("dir2").join("link")));
    assert!(leaf_readable(&perms, &dir.join("dir2").join("other")));
  }

  /// The ops that change a link itself (remove, rename, link, and one put
  /// in its place) act on it where it lives, as lstat does: a write rule
  /// naming the link, as written or through an alias of its folder, covers
  /// it through either; a link no rule names is judged where it lives.
  #[cfg(unix)]
  #[test]
  fn write_rules_naming_a_link_cover_it_through_an_aliased_folder() {
    let (_temp, dir) = aliased_link();
    let checks = |perms: &PermissionsContainer, path: &Path| {
      let path = || Cow::Owned(path.to_path_buf());
      [
        // remove, a recursive one, rename's oldpath, link's oldpath, and
        // a rename or link onto the link
        perms.check_open(path(), OpenAccessKind::WriteNoFollowLeaf, None),
        perms.check_open_strict(
          path(),
          OpenAccessKind::WriteNoFollowLeaf,
          None,
        ),
        perms.check_open_strict(
          path(),
          OpenAccessKind::ReadWriteNoFollowLeaf,
          None,
        ),
        perms.check_open(path(), OpenAccessKind::ReadWriteNoFollowLeaf, None),
      ]
      .map(|result| result.is_ok())
    };
    let deny_write = |rule: &Path| {
      let parser =
        RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
      let permissions = Permissions::from_options(
        &parser,
        &PermissionsOptions {
          allow_read: Some(vec![]),
          allow_write: Some(vec![]),
          deny_write: Some(vec![rule.to_string_lossy().into_owned()]),
          ..Default::default()
        },
      )
      .unwrap();
      PermissionsContainer::new(Arc::new(parser), permissions)
    };
    for rule in [dir.join("dir").join("link"), dir.join("alias").join("link")] {
      let perms = deny_write(&rule);
      for path in [dir.join("dir").join("link"), dir.join("alias").join("link")]
      {
        assert_eq!(checks(&perms, &path), [false; 4], "{rule:?} {path:?}");
      }
    }
    let perms = deny_write(&dir.join("secret"));
    for path in [dir.join("dir").join("link"), dir.join("alias").join("link")] {
      assert_eq!(checks(&perms, &path), [true; 4], "{path:?}");
    }
  }

  /// A link no rule names is judged by where it lives, not by where it
  /// points: one into a denied folder is readable itself.
  #[cfg(unix)]
  #[test]
  fn a_link_into_a_denied_folder_is_readable_itself() {
    let (_temp, dir) = aliased_link();
    let (_, perms) = deny_read_link(&dir.join("secret"));
    assert!(leaf_readable(&perms, &dir.join("dir").join("link")));
    assert!(leaf_readable(&perms, &dir.join("alias").join("link")));
    assert!(!opens(&perms, &dir.join("dir").join("link")));
  }

  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn deny_rule_naming_a_dangling_symlink_covers_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    // `link` -> `hop` -> `sub/../later`, which doesn't exist yet.
    let later = dir.join("later");
    let link = dir.join("link");
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::os::unix::fs::symlink("sub/../later", dir.join("hop")).unwrap();
    std::os::unix::fs::symlink("hop", &link).unwrap();
    let (rule, perms) = deny_read_link(&link);

    // The target appears later, then the links go: still denied.
    std::fs::create_dir(&later).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::fs::remove_file(dir.join("hop")).unwrap();
    assert!(query_denied(&rule, &later.join("f")));
    assert!(!opens(&perms, &later.join("f")));
    assert!(opens(&perms, &dir.join("sub").join("f")));
  }

  /// (Ende only.) A container from `options`, on the real file system.
  #[cfg(unix)]
  fn real_container(options: PermissionsOptions) -> PermissionsContainer {
    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let permissions = Permissions::from_options(&parser, &options).unwrap();
    PermissionsContainer::new(Arc::new(parser), permissions)
  }

  /// A local import whose path can't be resolved (a folder on it is a
  /// file) is still read where it was checked: as written, with no symlink
  /// allowed on the way, never by its path following links.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn file_import_that_doesnt_resolve_is_read_as_written() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::write(dir.join("a"), "").unwrap();
    let perms = real_container(PermissionsOptions {
      allow_read: Some(vec![]),
      deny_read: Some(vec![dir.join("secret").to_string_lossy().into()]),
      ..Default::default()
    });
    let path = dir.join("a").join("f.json");
    let specifier = Url::from_file_path(&path).unwrap();
    for kind in [CheckSpecifierKind::Static, CheckSpecifierKind::Dynamic] {
      let checked = perms.check_file_import(&specifier, kind, None).unwrap();
      assert!(checked.as_checked_path().canonicalized(), "{kind:?}");
      assert_eq!(&*checked, path.as_path(), "{kind:?}");
    }
  }

  /// The error printer's query decides as an import's check does: a grant
  /// matches the path as imported (here through a folder that links to the
  /// real one, as `/tmp` does on macOS), a deny rule where it really is. A
  /// missing file isn't resolved.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn file_import_query_decides_as_the_check() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir(dir.join("real")).unwrap();
    std::fs::write(dir.join("real").join("secret.txt"), "").unwrap();
    std::os::unix::fs::symlink("real", dir.join("alias")).unwrap();
    let path = dir.join("alias").join("secret.txt");
    let specifier = Url::from_file_path(&path).unwrap();

    let granted = real_container(PermissionsOptions {
      allow_read: Some(vec![path.to_string_lossy().into()]),
      ..Default::default()
    });
    granted
      .check_file_import(&specifier, CheckSpecifierKind::Dynamic, None)
      .unwrap();
    let (checked, state) = granted.query_file_import(&specifier, None).unwrap();
    assert_eq!(state, PermissionState::Granted);
    assert!(checked.resolved());
    assert_eq!(&*checked, dir.join("real").join("secret.txt").as_path());

    let denied = real_container(PermissionsOptions {
      allow_read: Some(vec![dir.to_string_lossy().into()]),
      deny_read: Some(vec![dir.join("real").to_string_lossy().into()]),
      ..Default::default()
    });
    assert!(
      denied
        .check_file_import(&specifier, CheckSpecifierKind::Dynamic, None)
        .is_err()
    );
    let (_, state) = denied.query_file_import(&specifier, None).unwrap();
    assert_eq!(state, PermissionState::Denied);

    let missing = Url::from_file_path(dir.join("missing.txt")).unwrap();
    let (checked, _) = granted.query_file_import(&missing, None).unwrap();
    assert!(!checked.resolved());
    let checked = granted
      .check_file_import(&missing, CheckSpecifierKind::Static, None)
      .unwrap();
    assert!(!checked.resolved());
  }

  /// On Windows the special-file guard holds an import only on a device
  /// path: a project on a network share imports its files with no flags.
  #[cfg(windows)]
  #[test]
  fn file_import_on_windows_guards_device_paths_only() {
    let perms = PermissionsContainer::new(
      Arc::new(RuntimePermissionDescriptorParser::new(
        sys_traits::impls::RealSys,
      )),
      Permissions::none_without_prompt(),
    );
    // Where a share's path resolves to (given as where an open landed, so
    // nothing is looked up on the network).
    let share = PathBuf::from(r"\\server\share\project\main.ts");
    let specifier = deno_path_util::url_from_file_path(&share).unwrap();
    let checked = perms
      .check_file_import(&specifier, CheckSpecifierKind::Static, Some(share))
      .unwrap();
    assert!(checked.as_checked_path().canonicalized());
    // `\\.\PhysicalDrive0`.
    let device = Url::parse("file://./PhysicalDrive0").unwrap();
    assert!(
      perms
        .check_file_import(&device, CheckSpecifierKind::Static, None)
        .is_err()
    );
  }

  /// An import is held to the special-file guard `Ende.readFile` applies,
  /// on the path it resolves to, with bare `--allow-read` too: a link into
  /// `/dev` needs all permissions. Under `-A` nothing is resolved.
  #[cfg(unix)]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn file_import_through_a_link_into_dev_needs_all_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::os::unix::fs::symlink("/dev", dir.join("l")).unwrap();
    let specifier =
      Url::from_file_path(dir.join("l").join("ende-not-a-device")).unwrap();
    let bare = real_container(PermissionsOptions {
      allow_read: Some(vec![]),
      ..Default::default()
    });
    for kind in [CheckSpecifierKind::Static, CheckSpecifierKind::Dynamic] {
      assert!(
        bare.check_file_import(&specifier, kind, None).is_err(),
        "{kind:?}"
      );
    }
    let all = PermissionsContainer::allow_all(Arc::new(
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys),
    ));
    let checked = all
      .check_file_import(&specifier, CheckSpecifierKind::Static, None)
      .unwrap();
    assert!(!checked.as_checked_path().canonicalized());
  }

  /// On Linux, as `Ende.readFile`: an import of a link to
  /// `/proc/self/environ` needs env access, with bare `--allow-read` too.
  #[cfg(target_os = "linux")]
  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn file_import_through_a_link_to_environ_needs_env_access() {
    let temp = tempfile::tempdir().unwrap();
    let dir = std::fs::canonicalize(temp.path()).unwrap();
    std::os::unix::fs::symlink("/proc/self/environ", dir.join("env")).unwrap();
    let specifier = Url::from_file_path(dir.join("env")).unwrap();
    let bare = real_container(PermissionsOptions {
      allow_read: Some(vec![]),
      ..Default::default()
    });
    assert!(
      bare
        .check_file_import(&specifier, CheckSpecifierKind::Static, None)
        .is_err()
    );
    let with_env = real_container(PermissionsOptions {
      allow_read: Some(vec![]),
      allow_env: Some(vec![]),
      ..Default::default()
    });
    assert!(
      with_env
        .check_file_import(&specifier, CheckSpecifierKind::Static, None)
        .is_ok()
    );
  }
}
