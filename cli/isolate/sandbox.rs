// Copyright 2018-2026 the Ende authors. MIT license.

//! The sandboxes of `isolate` rules: each runs the modules its rule matches
//! in a worker of its own, with the rule's grant checked together with the
//! app's live permissions (see `PermissionsContainer::chained_to`).
//!
//! - An import from outside a sandbox into a module it holds is served a
//!   generated proxy module (`isolate:` specifiers, see [`proxy_specifier`]):
//!   one async function per exported function and a snapshot per constant,
//!   each a call into the sandbox's worker (`runtime/js/11_workers.js`).
//! - The worker starts from [`HARNESS`], which loads entries when the app
//!   asks and serves its calls. Its loader holds only the sandbox's own
//!   static graph (`CliModuleLoader`), so anything else is checked against
//!   the sandbox's permissions.
//! - Its permissions come from ende.json alone, through
//!   [`CliSandboxWorkerProvider`], never from JS.
//! - Its package may import another rule's package the same way, through
//!   that package's proxy: it then runs in a sandbox nested in this one,
//!   whose permissions are chained to this sandbox's (see
//!   `op_create_sandbox_worker`).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use deno_error::JsErrorBox;
use deno_graph::ModuleGraph;
use ende_config::ende_json::IsolateConfig;
use ende_core::ModuleSpecifier;
use ende_core::parking_lot::Mutex;
use ende_core::serde_json;
use ende_core::url::Url;
use ende_runtime::ende_permissions::Permissions;
use ende_runtime::ende_permissions::PermissionsContainer;
use ende_runtime::ende_permissions::PermissionsOptions;
use ende_runtime::ende_permissions::RuntimePermissionDescriptorParser;
use ende_runtime::ops::worker_host::SandboxWorkerProvider;
use ende_runtime::ops::worker_host::SandboxWorkerSpec;

use super::Classifier;
use super::SandboxId;
use super::exports::Requested;
use super::exports::module_exports;
use super::exports::requested_exports;
use super::manifests;
use super::paths_of;
use crate::args::CliLockfile;
use crate::args::extension_grant_permissions_options;
use crate::graph_container::MainModuleGraphContainer;
use crate::graph_container::ModuleGraphContainer;
use crate::sys::CliSys;

type RequestedByImporter = Option<Arc<HashMap<String, Requested>>>;

/// The scheme of the proxy modules the app imports sandboxed modules
/// through.
pub const ISOLATE_SCHEME: &str = "isolate";

/// The `isolate` rules of an app and what they've started.
pub struct SandboxRegistry {
  config: IsolateConfig,
  classifier: Classifier,
  sys: CliSys,
  desc_parser: Arc<RuntimePermissionDescriptorParser<CliSys>>,
  /// The app's own permissions as configured, to warn about grants wider
  /// than them.
  app_options: PermissionsOptions,
  /// What no sandbox may write: the app's config, import map, lockfile,
  /// vendor folder and module cache.
  protected_paths: Vec<PathBuf>,
  main_graph: Arc<MainModuleGraphContainer>,
  /// The paths of `file:` URLs, as written and with symlinks resolved.
  paths: Mutex<HashMap<Url, Vec<PathBuf>>>,
  /// What each importer asks each sandboxed module for (see
  /// [`Self::requested_by`]), with a hash of the code it was read from;
  /// `None` when it doesn't parse.
  requested: Mutex<HashMap<ModuleSpecifier, (u64, RequestedByImporter)>>,
  /// Every name each module was found by in any graph of this run (its
  /// URL and those that redirected to it), by the module: a sandbox's
  /// worker that loads a module another thread's graph found through a
  /// redirect must put it under the same rule (see [`Self::sandbox_of`]).
  /// Only graphs add to it, never JS.
  known_names: Mutex<HashMap<ModuleSpecifier, Vec<ModuleSpecifier>>>,
  /// The rules whose too-wide grant was warned about.
  warned_grants: Mutex<HashSet<SandboxId>>,
  warned_unmatched: Mutex<bool>,
  /// Pins each rule's grant and its entries' manifests once approved.
  lockfile: Option<Arc<CliLockfile>>,
  /// `--no-lock` was given on the command line: sandboxes run unpinned,
  /// with a warning. Without it, a missing lockfile (`"lock": false` in the
  /// config) is an error.
  no_lock_flag: bool,
  /// The folder of the root ende.json, which the lockfile names local
  /// entries relative to.
  root_dir: Url,
  /// The sandboxes the app imported, with what they run with.
  prepared: Mutex<HashMap<SandboxId, Arc<PreparedSandbox>>>,
  /// The rules whose "Recorded" notice this run printed: one per rule.
  noticed: Mutex<HashSet<SandboxId>>,
  /// The folder commands run from, for the `ende install --entrypoint`
  /// command a block message prints.
  cwd: PathBuf,
  /// What rule B checks write grants against, kept for write roots.
  write_context: std::sync::OnceLock<WriteContext>,
  /// Whether the write grants hold no code (checked once, see
  /// [`Self::check_write_grants_against_graph`]).
  grants_hold_no_code: std::sync::OnceLock<Result<(), String>>,
}

/// A sandbox whose entries' manifests were read and whose pin was checked.
struct PreparedSandbox {
  /// Its grant ∩ its entries' manifests (the app's permissions apply on
  /// top, through the chain).
  options: PermissionsOptions,
  /// Its grant alone, and the grant ∩ each manifest by entry, to say which
  /// manifests withhold what a denial asks for. Empty without manifests.
  narrowing: Option<(PermissionsOptions, Vec<(String, PermissionsOptions)>)>,
  /// The entries counted, by lockfile key, with the `permissions` of the
  /// manifest each declares.
  entries: Mutex<BTreeMap<String, Option<serde_json::Value>>>,
  /// The modules those entries name. The app's loader may reach one by
  /// another specifier (a jsr import by its registry URL), which is the
  /// same entry.
  modules: Mutex<HashSet<ModuleSpecifier>>,
}

impl SandboxRegistry {
  #[allow(clippy::too_many_arguments, reason = "set up once, by the factory")]
  pub fn new(
    config: IsolateConfig,
    jsr_url: &Url,
    desc_parser: Arc<RuntimePermissionDescriptorParser<CliSys>>,
    app_options: PermissionsOptions,
    protected_paths: Vec<PathBuf>,
    main_graph: Arc<MainModuleGraphContainer>,
    lockfile: Option<Arc<CliLockfile>>,
    no_lock_flag: bool,
    root_dir: Url,
    cwd: PathBuf,
  ) -> Self {
    let sys = CliSys::default();
    Self {
      classifier: Classifier::new(&config, jsr_url, &sys),
      config,
      sys,
      desc_parser,
      app_options,
      protected_paths,
      main_graph,
      paths: Default::default(),
      requested: Default::default(),
      warned_grants: Default::default(),
      warned_unmatched: Default::default(),
      known_names: Default::default(),
      lockfile,
      no_lock_flag,
      root_dir,
      prepared: Default::default(),
      noticed: Default::default(),
      cwd,
      write_context: Default::default(),
      grants_hold_no_code: Default::default(),
    }
  }

  /// The sandbox the module `specifier` resolves to in `graph` belongs to,
  /// with the names `graph` and the app's main graph give it: a graph built
  /// for one load (a proxy module's, a worker's) may not hold the redirects
  /// that led to the module, which the main graph does, and every part of a
  /// run must put a module under the same rule.
  pub fn sandbox_of(
    &self,
    graph: &ModuleGraph,
    specifier: &ModuleSpecifier,
  ) -> Option<SandboxId> {
    let names = self.names_of(graph, specifier);
    let names = names.iter().collect::<Vec<_>>();
    self
      .classifier
      .sandbox_of_names(&names, &|url| self.cached_paths(url))
  }

  /// The error for the module `specifier` resolves to, if two rules make
  /// it ambiguous (see `super::classify`): the same on every path that
  /// would load it.
  pub fn ambiguity_error(
    &self,
    graph: &ModuleGraph,
    specifier: &ModuleSpecifier,
  ) -> Option<JsErrorBox> {
    let names = self.names_of(graph, specifier);
    let names = names.iter().collect::<Vec<_>>();
    let (first, second) = self
      .classifier
      .ambiguity_of_names(&names, &|url| self.cached_paths(url))?;
    Some(JsErrorBox::type_error(super::ambiguous_rule_message(
      graph.resolve(specifier),
      self.matcher(first),
      self.matcher(second),
    )))
  }

  /// Every name of the module `specifier` resolves to: those `graph` and
  /// the main graph give it, and those any graph of this run gave it
  /// before (recorded here for the next one).
  fn names_of(
    &self,
    graph: &ModuleGraph,
    specifier: &ModuleSpecifier,
  ) -> Vec<ModuleSpecifier> {
    let main = self.main_graph.graph();
    let target = graph.resolve(specifier).clone();
    let mut known = self.known_names.lock();
    let names = known.entry(target.clone()).or_insert_with(|| vec![target]);
    for graph in [graph, &main] {
      for name in super::Classifier::names_of(graph, specifier) {
        if !names.contains(name) {
          names.push(name.clone());
        }
      }
    }
    names.clone()
  }

  /// Whether `specifier` is one of sandbox `id`'s own modules: the module
  /// the classifier puts under rule `id` (with every name and path it has,
  /// see `Classifier::sandbox_of`). For a folder rule its file must also
  /// really be in the folder, with symlinks resolved, never only by the
  /// path it is reached through: a link in the folder doesn't make what it
  /// points at the sandbox's.
  pub fn is_own(
    &self,
    id: SandboxId,
    graph: &ModuleGraph,
    specifier: &ModuleSpecifier,
  ) -> bool {
    if self.sandbox_of(graph, specifier) != Some(id) {
      return false;
    }
    if !self.classifier.is_folder_rule(id) {
      return true;
    }
    let target = graph.resolve(specifier);
    if target.scheme() != "file" {
      return false;
    }
    let (Some(folder), Ok(path)) = (
      self.classifier.canonical_folder(id, &self.sys),
      deno_path_util::url_to_file_path(target),
    ) else {
      return false;
    };
    real_path(&path).is_some_and(|real| real.starts_with(&folder))
  }

  /// Errors if `graph` holds a module two rules match without one lying
  /// inside the other (see `super::classify`): running it in either
  /// sandbox could give it a grant meant for other code.
  pub fn check_unambiguous(
    &self,
    graph: &ModuleGraph,
  ) -> Result<(), JsErrorBox> {
    let classification =
      super::classify(graph, &self.config, &self.classifier.jsr_url, &self.sys);
    match classification.ambiguity_error(&self.config) {
      Some(message) => Err(JsErrorBox::type_error(message)),
      None => Ok(()),
    }
  }

  /// `paths_of(url)`, cached for the life of the registry.
  fn cached_paths(&self, url: &Url) -> Vec<PathBuf> {
    if let Some(paths) = self.paths.lock().get(url) {
      return paths.clone();
    }
    let paths = paths_of(url, &self.sys);
    self.paths.lock().insert(url.clone(), paths.clone());
    paths
  }

  /// The matcher of a rule, as written in ende.json.
  pub fn matcher(&self, id: SandboxId) -> &str {
    self
      .config
      .rules
      .get_index(id.0)
      .map(|(matcher, _)| matcher.as_str())
      .unwrap_or_default()
  }

  pub fn id_of(&self, matcher: &str) -> Result<SandboxId, JsErrorBox> {
    self
      .config
      .rules
      .get_index_of(matcher)
      .map(SandboxId)
      .ok_or_else(|| {
        JsErrorBox::type_error(format!(
          "ende.json has no isolate rule \"{matcher}\""
        ))
      })
  }

  /// The main module of the worker of sandbox `id`: [`HARNESS`] as a
  /// `data:` URL.
  pub fn harness_url(&self, id: SandboxId) -> ModuleSpecifier {
    let code = HARNESS.replace("__ENDE_RULE__", &js_string(self.matcher(id)));
    let url = format!(
      "data:application/javascript;base64,{}",
      base64::engine::general_purpose::STANDARD.encode(code)
    );
    ModuleSpecifier::parse(&url).unwrap()
  }

  /// Warns once for each rule that matches nothing in `graph`, the app's
  /// static graph.
  pub fn warn_unmatched(&self, graph: &ModuleGraph) {
    let mut warned = self.warned_unmatched.lock();
    if *warned {
      return;
    }
    *warned = true;
    let classification =
      super::classify(graph, &self.config, &self.classifier.jsr_url, &self.sys);
    for warning in classification.warnings(&self.config) {
      log::warn!("{} {}", crate::colors::yellow("Warning"), warning);
    }
  }

  /// What the import of `raw` in `referrer` asks for, read from `code`, the
  /// code that runs (parsed once per version of it). When that code can't
  /// be read, every export that can cross.
  pub fn requested_by(
    &self,
    referrer: &ModuleSpecifier,
    raw: &str,
    code: Option<String>,
  ) -> Requested {
    let requested = code.and_then(|code| {
      let hash = {
        use std::hash::Hash;
        use std::hash::Hasher;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        code.hash(&mut hasher);
        hasher.finish()
      };
      let cached = self.requested.lock().get(referrer).cloned();
      match cached {
        Some((cached_hash, requested)) if cached_hash == hash => requested,
        _ => {
          let requested = requested_exports(referrer, &code).map(Arc::new);
          self
            .requested
            .lock()
            .insert(referrer.clone(), (hash, requested.clone()));
          requested
        }
      }
    });
    match requested.as_ref().and_then(|requested| requested.get(raw)) {
      Some(requested) => requested.clone(),
      None => Requested {
        names: Default::default(),
        all: true,
      },
    }
  }

  /// The code of the proxy module for `entry`, a module of a sandbox, asked
  /// for `requested`. Importing an export that can't cross, as the source
  /// shows, is an error here; one whose kind shows only when the sandbox
  /// runs is an error when the proxy runs.
  pub fn proxy_module(
    &self,
    graph: &ModuleGraph,
    entry: &ModuleSpecifier,
    requested: &Requested,
  ) -> Result<String, JsErrorBox> {
    let target = graph.resolve(entry).clone();
    let Some(id) = self.sandbox_of(graph, &target) else {
      return Err(JsErrorBox::type_error(format!(
        "\"{target}\" isn't in a sandbox: no isolate rule in ende.json matches it"
      )));
    };
    let rule = self.matcher(id);
    match graph.get(&target) {
      Some(deno_graph::Module::Js(_)) => {}
      Some(_) => {
        return Err(JsErrorBox::type_error(format!(
          "\"{target}\" is in the sandbox of isolate[\"{rule}\"], and only its JavaScript and TypeScript modules can be imported from outside it"
        )));
      }
      None => {
        return Err(JsErrorBox::type_error(format!(
          "\"{target}\" (in the sandbox of isolate[\"{rule}\"]) wasn't loaded"
        )));
      }
    }
    let exports = module_exports(graph, &target);
    let lazy = self.config.rules[id.0].lazy;
    let mut named = Vec::new();
    for name in &requested.names {
      match exports.names.get(name) {
        Some(kind) => {
          if let Some(what) = unsupported_export(name, kind) {
            return Err(cannot_import(rule, &target, name, what));
          }
          if lazy && let Some(what) = lazy_refused(kind) {
            return Err(JsErrorBox::type_error(lazy_refusal_message(
              rule,
              target.as_str(),
              name,
              what,
              false,
            )));
          }
          named.push(name.clone());
        }
        // V8 reports the missing export at the import.
        None if exports.complete => {}
        // An `export *` the source doesn't show: the sandbox decides, which
        // a lazy rule can't wait for.
        None if lazy => {
          return Err(JsErrorBox::type_error(lazy_refusal_message(
            rule,
            target.as_str(),
            name,
            LAZY_UNREAD,
            false,
          )));
        }
        None => named.push(name.clone()),
      }
    }
    if lazy && requested.all {
      // A namespace or dynamic import takes every export, so every one
      // must be a function, and the list must be all there is.
      for (name, kind) in &exports.names {
        if let Some(what) = lazy_refused(kind).or_else(|| {
          // A `then` or a `let` the namespace leaves out when not lazy.
          unsupported_export(name, kind)
        }) {
          return Err(JsErrorBox::type_error(lazy_refusal_message(
            rule,
            target.as_str(),
            name,
            what,
            true,
          )));
        }
      }
      if !exports.complete {
        return Err(JsErrorBox::type_error(lazy_refusal_message(
          rule,
          target.as_str(),
          "*",
          LAZY_UNREAD,
          true,
        )));
      }
    }
    let implicit = if requested.all {
      exports
        .names
        .iter()
        .filter(|(name, kind)| {
          unsupported_export(name, kind).is_none()
            && !requested.names.contains(*name)
        })
        .map(|(name, _)| name.clone())
        .collect()
    } else {
      Vec::new()
    };
    self.check_entry(id, entry, &target)?;
    let sync = self.config.rules[id.0].sync;
    Ok(proxy_module_code(
      rule, &target, &named, &implicit, sync, lazy,
    ))
  }

  /// Prepares sandbox `id` when the app first imports it: reads the
  /// manifests of its entries in the app's graph, works out what it runs
  /// with and checks its pin. An entry imported after that (a computed
  /// `import()`) is checked on its own: it is recorded like the others, and
  /// a manifest of its own that the running sandbox doesn't already apply
  /// is an error, since the sandbox's permissions are set when it starts.
  fn check_entry(
    &self,
    id: SandboxId,
    entry: &ModuleSpecifier,
    target: &ModuleSpecifier,
  ) -> Result<(), JsErrorBox> {
    let prepared = self.prepare(id, Some((entry, target)))?;
    let key = self.entry_key(entry, target);
    if prepared.modules.lock().contains(target)
      || prepared.entries.lock().contains_key(&key)
    {
      return Ok(());
    }
    let rule = self.matcher(id);
    let graph = self.main_graph.graph();
    let manifest = manifests::read_manifest(rule, &graph, target)?;
    if let Some(json) = manifest.as_ref().map(|m| &m.permissions_json)
      && !prepared
        .entries
        .lock()
        .values()
        .any(|counted| counted.as_ref() == Some(json))
    {
      return Err(JsErrorBox::type_error(format!(
        "\"{target}\" declares a manifest of its own, but it was first imported after the sandbox of isolate[\"{rule}\"] started, which runs with the manifests of the entries the app's module graph held then. Import it from a module the app imports statically (a dynamic import the graph reaches only through a computed import, or with --unstable-lazy-dynamic-imports, comes too late), so its manifest counts from the start"
      )));
    }
    let json = manifest.as_ref().map(|m| m.permissions_json.clone());
    let mut manifests = prepared
      .entries
      .lock()
      .iter()
      .map(|(key, manifest)| {
        (
          key.clone(),
          manifest.clone().unwrap_or(serde_json::Value::Null),
        )
      })
      .collect::<BTreeMap<_, _>>();
    manifests
      .insert(key.clone(), json.clone().unwrap_or(serde_json::Value::Null));
    self.check_rule_pin(
      id,
      &prepared.options,
      manifests,
      std::slice::from_ref(target),
    )?;
    prepared.entries.lock().insert(key, json);
    prepared.modules.lock().insert(target.clone());
    Ok(())
  }

  /// The key the lockfile names entry `entry` (naming `target`) by.
  fn entry_key(
    &self,
    entry: &ModuleSpecifier,
    target: &ModuleSpecifier,
  ) -> String {
    manifests::entry_key(
      entry,
      target,
      &self.root_dir,
      &self.classifier.jsr_url,
    )
  }

  /// The key of rule `id`'s pin (see [`super::rule_key`]).
  pub fn rule_key(&self, id: SandboxId) -> String {
    let (matcher, rule) = self.config.rules.get_index(id.0).unwrap();
    super::rule_key(matcher, &rule.matcher, &self.root_dir)
  }

  /// What a first pin of rule `id` yields to: each other rule that `graph`
  /// puts a module rule `id` covers under, with its grant. Only what the
  /// graph shows: an earlier rule that covers none of those modules yet (a
  /// symlinked folder pointing elsewhere, a URL no redirect reaches) takes
  /// them later only with approval.
  fn first_yields(
    &self,
    id: SandboxId,
    graph: &ModuleGraph,
  ) -> Vec<ende_lockfile::IsolateYield> {
    let key = self.rule_key(id);
    let (written, rule) = self.config.rules.get_index(id.0).unwrap();
    let alone = IsolateConfig {
      rules: [(written.clone(), rule.clone())].into_iter().collect(),
    };
    let covered =
      super::classify(graph, &alone, &self.classifier.jsr_url, &self.sys);
    let mut yields: Vec<ende_lockfile::IsolateYield> = Vec::new();
    for module in covered.sandboxes.keys() {
      let Some(other) = self.sandbox_of(graph, module) else {
        continue;
      };
      let other_key = self.rule_key(other);
      if other_key != key
        && !yields.iter().any(|yielded| yielded.rule == other_key)
      {
        yields.push(ende_lockfile::IsolateYield {
          rule: other_key,
          grant: self.config.rules[other.0].permissions_json.clone(),
        });
      }
    }
    yields
  }

  /// How `root`, an entry point, is shown in a command to type.
  fn shown_root(&self, root: &ModuleSpecifier) -> String {
    super::shown_module(&self.cwd, root)
  }

  /// `ende install --entrypoint` with what approves this run of sandbox
  /// `id`: the run's entry points that reach the sandbox statically (or are
  /// its entries), or else `modules`, the entries the run imports (a
  /// sandbox reached only through a computed import, or from `ende eval`).
  fn entrypoint_command(
    &self,
    id: SandboxId,
    modules: &[ModuleSpecifier],
  ) -> String {
    let graph = self.main_graph.graph();
    let mut roots = graph
      .roots
      .iter()
      .filter(|root| matches!(root.scheme(), "file" | "http" | "https" | "jsr"))
      .filter(|root| !root.path().contains("$ende$"))
      .filter(|root| {
        self.sandbox_of(&graph, root) == Some(id) || {
          let segment = graph.segment(std::slice::from_ref(*root));
          !manifests::sandbox_entries(&segment, id, &|specifier| {
            self.sandbox_of(&segment, specifier)
          })
          .is_empty()
        }
      })
      .map(|root| self.shown_root(root))
      .collect::<Vec<_>>();
    if roots.is_empty() {
      roots = modules
        .iter()
        .map(|module| self.shown_root(module))
        .collect();
    }
    if roots.is_empty() {
      "ende install --entrypoint <the module you run>".to_string()
    } else {
      format!("ende install --entrypoint {}", roots.join(" "))
    }
  }

  /// Checks rule `id`'s pin for this run, which gets `options` and
  /// imports entries with `manifests` (`modules`: the modules), recording
  /// what needs no approval. (That no module another pin covers moved here
  /// is `super::PinChecks`'s job, done when the graph loads.)
  fn check_rule_pin(
    &self,
    id: SandboxId,
    options: &PermissionsOptions,
    manifests: BTreeMap<String, serde_json::Value>,
    modules: &[ModuleSpecifier],
  ) -> Result<(), JsErrorBox> {
    let (rule, config) = self.config.rules.get_index(id.0).unwrap();
    let key = self.rule_key(id);
    let grant = extension_grant_permissions_options(&config.permissions)
      .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
    let approved = self
      .lockfile
      .as_ref()
      .and_then(|lockfile| lockfile.lock().isolate_rule(&key).cloned());
    let notice = !self.noticed.lock().contains(&id);
    let mut pin = manifests::decide_run(
      manifests::RunInputs {
        key,
        matcher: rule,
        grant_json: &config.permissions_json,
        grant: &grant,
        options,
        manifests: &manifests,
        yields_to: match approved {
          Some(_) => Vec::new(),
          None => self.first_yields(id, &self.main_graph.graph()),
        },
        root_dir: &self.root_dir,
        entrypoint_command: String::new(),
        notice,
      },
      approved.as_ref(),
      self.desc_parser.as_ref(),
    )?;
    // (Ende only.) A first record names it too, should the lockfile be
    // frozen (see `crate::pins::Pinned::first_record_command`).
    if !pin.needs_approval.is_empty() || approved.is_none() {
      pin.approve_command = self.entrypoint_command(id, modules);
    }
    let noticed = crate::pins::Pinned::notice(&pin);
    crate::pins::check_pin(&pin, self.lockfile.as_deref(), self.no_lock_flag)?;
    if noticed {
      self.noticed.lock().insert(id);
    }
    Ok(())
  }

  /// Sandbox `id` as the app's graph has it now, with `first` (an entry
  /// and its module) if that is the import that prepares it (see
  /// [`Self::check_entry`]).
  fn prepare(
    &self,
    id: SandboxId,
    first: Option<(&ModuleSpecifier, &ModuleSpecifier)>,
  ) -> Result<Arc<PreparedSandbox>, JsErrorBox> {
    if let Some(prepared) = self.prepared.lock().get(&id) {
      return Ok(prepared.clone());
    }
    let (rule, config) = self.config.rules.get_index(id.0).unwrap();
    let graph = self.main_graph.graph();
    let mut entries = manifests::sandbox_entries(&graph, id, &|specifier| {
      self.sandbox_of(&graph, specifier)
    });
    if let Some((entry, target)) = first
      && !entries.values().any(|counted| counted == target)
    {
      entries.insert(entry.clone(), target.clone());
    }
    // One entry per module: a jsr import and its registry URL are the same.
    let mut modules = HashSet::new();
    entries.retain(|_, target| modules.insert(target.clone()));
    let sandboxed = entries.clone();
    let mut read: BTreeMap<String, Option<crate::extensions::PackageManifest>> =
      BTreeMap::new();
    for (entry, target) in &entries {
      let manifest = manifests::read_manifest(rule, &graph, target)?;
      read.insert(self.entry_key(entry, target), manifest);
    }
    let grant = extension_grant_permissions_options(&config.permissions)
      .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
    let mut per_entry = Vec::new();
    for (key, manifest) in &read {
      if let Some(manifest) = manifest {
        let (narrowed, _) = manifests::effective_options(
          rule,
          &grant,
          std::iter::once((key.as_str(), manifest)),
          self.desc_parser.as_ref(),
        )?;
        per_entry.push((key.clone(), narrowed));
      }
    }
    let narrowing = (!per_entry.is_empty()).then(|| {
      let mut grant = grant.clone();
      grant.prompt = false;
      (grant, per_entry)
    });
    let (options, warnings) = manifests::effective_options(
      rule,
      &grant,
      read
        .iter()
        .filter_map(|(key, manifest)| Some((key.as_str(), manifest.as_ref()?))),
      self.desc_parser.as_ref(),
    )?;
    let entries = read
      .iter()
      .map(|(key, manifest)| {
        (
          key.clone(),
          manifest
            .as_ref()
            .map(|manifest| manifest.permissions_json.clone()),
        )
      })
      .collect::<BTreeMap<_, _>>();
    let targets = sandboxed.values().cloned().collect::<Vec<_>>();
    self.check_rule_pin(
      id,
      &options,
      entries
        .iter()
        .map(|(key, manifest)| {
          (
            key.clone(),
            manifest.clone().unwrap_or(serde_json::Value::Null),
          )
        })
        .collect(),
      &targets,
    )?;
    let mut map = self.prepared.lock();
    if let Some(existing) = map.get(&id) {
      return Ok(existing.clone());
    }
    let prepared = Arc::new(PreparedSandbox {
      options,
      narrowing,
      entries: Mutex::new(entries),
      modules: Mutex::new(modules),
    });
    map.insert(id, prepared.clone());
    drop(map);
    for warning in warnings {
      log::warn!("{} {}", crate::colors::yellow("Warning"), warning);
    }
    Ok(prepared)
  }

  /// `container`, sandbox `id`'s, with what explains a denial its
  /// manifests cause (see `ManifestNarrowing`).
  fn with_manifest_narrowing(
    &self,
    id: SandboxId,
    container: PermissionsContainer,
  ) -> Result<PermissionsContainer, JsErrorBox> {
    let prepared = self.prepare(id, None)?;
    let Some((grant, per_entry)) = &prepared.narrowing else {
      return Ok(container);
    };
    let build = |options: &PermissionsOptions| {
      Permissions::from_options(self.desc_parser.as_ref(), options)
        .map(|permissions| {
          PermissionsContainer::new(self.desc_parser.clone(), permissions)
            .with_import_symlinks_resolved()
        })
        .map_err(|err| JsErrorBox::type_error(err.to_string()))
    };
    let mut manifests = Vec::with_capacity(per_entry.len());
    for (entry, options) in per_entry {
      manifests.push((entry.clone(), build(options)?));
    }
    Ok(container.with_manifest_narrowing(
      ende_runtime::ende_permissions::ManifestNarrowing::new(
        build(grant)?,
        manifests,
      ),
    ))
  }

  /// (Ende only.) Each declared rule the lockfile has no pin of (see
  /// [`super::unrecorded_rules`]). Empty without a lockfile.
  pub fn unrecorded_rules(&self) -> Vec<String> {
    let Some(lockfile) = &self.lockfile else {
      return Vec::new();
    };
    super::unrecorded_rules(
      &self.config,
      &self.root_dir,
      &lockfile.lock().content.isolate,
    )
  }

  /// `ende install`: drops the pins of rules no longer declared, records
  /// grant changes, with `--entrypoint` approves the moves of the entry
  /// points' modules from one pin to another rule (see `super::PinChecks`), and with `--entrypoint` (`app`: the
  /// entry points' graph and the entry points) adds each entry point's run
  /// to what's approved. It asks before recording what needs approval;
  /// `approval.yes` approves without asking, and without a terminal changes
  /// need it.
  /// It never removes an approved run, and reads no entry again, so nothing
  /// it can't load gets it stuck or resets anything.
  pub fn approve_changes(
    &self,
    app: Option<(&ModuleGraph, &[ModuleSpecifier])>,
    approval: crate::pins::Approval,
  ) -> Result<(), ende_core::error::AnyError> {
    let Some(lockfile) = &self.lockfile else {
      return Ok(());
    };
    let keys = (0..self.config.rules.len())
      .map(|index| self.rule_key(SandboxId(index)))
      .collect::<Vec<_>>();
    let pinned = lockfile.lock().content.isolate.clone();
    // The entry points' modules that another pin covers, by the rule they
    // now fall under, with that pin. (One that falls under no rule is the
    // removal of its rule, below.)
    let mut moves: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    if let Some((graph, _)) = app
      && let Some(checks) = super::PinChecks::new(
        &self.config,
        &pinned,
        &self.root_dir,
        &self.classifier.jsr_url,
        &self.cwd,
      )
    {
      for found in checks.moves(graph) {
        if let (Some(module), Some(now)) = (&found.module, found.now) {
          let list = moves.entry(now).or_default();
          let item = (found.pin, checks.shown(module));
          if !list.contains(&item) {
            list.push(item);
          }
        }
      }
    }
    // (Ende only.) What approves a refusal: this `ende install`, as run.
    let approve_command = match app {
      Some((_, roots)) => format!(
        "ende install --entrypoint {}",
        roots
          .iter()
          .map(|root| self.shown_root(root))
          .collect::<Vec<_>>()
          .join(" ")
      ),
      None => "ende install".to_string(),
    };
    let mut reached = HashSet::new();
    let mut items = Vec::new();
    for (index, (matcher, config)) in self.config.rules.iter().enumerate() {
      let id = SandboxId(index);
      let key = self.rule_key(id);
      let approved = pinned.get(&key);
      let moves = moves.remove(&key).unwrap_or_default();
      let grant = extension_grant_permissions_options(&config.permissions)?;
      let mut runs = Vec::new();
      if let Some((graph, roots)) = app {
        for root in roots {
          let segment = graph.segment(std::slice::from_ref(root));
          let mut modules = HashSet::new();
          let mut read = BTreeMap::new();
          for (entry, target) in
            manifests::sandbox_entries(&segment, id, &|specifier| {
              self.sandbox_of(&segment, specifier)
            })
          {
            if !modules.insert(target.clone()) {
              continue;
            }
            let manifest =
              manifests::read_manifest(matcher, &segment, &target)?;
            read.insert(self.entry_key(&entry, &target), manifest);
          }
          // An entry point that is itself an entry: a run that imports
          // just it, as a computed import does.
          if read.is_empty()
            && self.sandbox_of(&segment, root) == Some(id)
            && matches!(segment.get(root), Some(deno_graph::Module::Js(_)))
          {
            let target = segment.resolve(root).clone();
            let manifest =
              manifests::read_manifest(matcher, &segment, &target)?;
            read.insert(self.entry_key(root, &target), manifest);
          }
          if read.is_empty() {
            continue;
          }
          reached.insert(root.clone());
          let (options, _) = manifests::effective_options(
            matcher,
            &grant,
            read.iter().filter_map(|(key, manifest)| {
              Some((key.as_str(), manifest.as_ref()?))
            }),
            self.desc_parser.as_ref(),
          )?;
          let manifests = read
            .into_iter()
            .map(|(key, manifest)| {
              (
                key,
                manifest
                  .map(|manifest| manifest.permissions_json)
                  .unwrap_or(serde_json::Value::Null),
              )
            })
            .collect();
          runs.push((self.shown_root(root), options, manifests));
        }
      }
      if let Some(pin) = manifests::decide_install(
        manifests::InstallInputs {
          key,
          matcher,
          grant_json: &config.permissions_json,
          grant: &grant,
          moves,
          yields_to: match (approved, app) {
            (None, Some((graph, _))) => self.first_yields(id, graph),
            _ => Vec::new(),
          },
          runs,
          root_dir: &self.root_dir,
          approve_command: approve_command.clone(),
        },
        approved,
        self.desc_parser.as_ref(),
      )? {
        items.push(pin);
      }
    }
    // A rule ende.json no longer declares: dropping its pin would run what
    // it sandboxed in the app (or under another rule), so that needs
    // approval too; a run that imports a module it covers is refused until
    // then (see `super::PinChecks`).
    for (key, pin) in &pinned {
      if !keys.contains(key) {
        items.push(manifests::RulePin::removal(key, pin));
      }
    }
    if let Some((_, roots)) = app {
      for root in roots.iter().filter(|root| !reached.contains(*root)) {
        log::warn!(
          "{} {} imports no sandboxed module, so `ende install --entrypoint` approves nothing for it.",
          crate::colors::yellow("Warning"),
          self.shown_root(root)
        );
      }
    }
    crate::pins::approve_changes(items, lockfile, approval)
  }

  /// The error for an import, in a worker that sandbox `outer` started, of
  /// a module in another sandbox: only the sandbox's own worker starts the
  /// sandboxes nested in it.
  pub fn nested_in_worker_error(
    &self,
    outer: SandboxId,
    inner: SandboxId,
    specifier: &ModuleSpecifier,
    referrer: &str,
  ) -> JsErrorBox {
    JsErrorBox::type_error(format!(
      "\"{specifier}\" is in the sandbox of isolate[\"{}\"], and it is imported in a worker that the sandbox of isolate[\"{}\"] started (by {referrer}). A sandbox imports another rule's package only in its own worker, not in a worker it starts",
      self.matcher(inner),
      self.matcher(outer),
    ))
  }

  /// The error for loading, in sandbox `outer`'s worker, a module of
  /// another sandbox as code: it runs only in a sandbox of its own, nested
  /// in this one, behind its proxy.
  pub fn nested_load_error(
    &self,
    outer: SandboxId,
    inner: SandboxId,
    specifier: &ModuleSpecifier,
  ) -> JsErrorBox {
    JsErrorBox::type_error(format!(
      "\"{specifier}\" is in the sandbox of isolate[\"{}\"], so it runs only there, imported from inside the sandbox of isolate[\"{}\"] through its proxy",
      self.matcher(inner),
      self.matcher(outer),
    ))
  }

  /// The permissions of sandbox `id`'s worker: its grant ∩ its entries'
  /// manifests, never prompting,
  /// with every path no sandbox may write denied: the protected paths, the
  /// app's local modules outside this sandbox (including other sandboxes'),
  /// and the folders of the other folder rules.
  fn worker_options(
    &self,
    id: SandboxId,
  ) -> Result<PermissionsOptions, JsErrorBox> {
    let mut options = self.prepare(id, None)?.options.clone();
    options.prompt = false;

    let mut denied = self.protected_paths.clone();
    denied.extend(self.classifier.other_folders(id));
    let graph = self.main_graph.graph();
    for module in graph.modules() {
      let specifier = module.specifier();
      if specifier.scheme() == "file"
        && self.sandbox_of(&graph, specifier) != Some(id)
      {
        denied.extend(paths_of(specifier, &self.sys));
      }
    }
    if !denied.is_empty() {
      let deny_write = options.deny_write.get_or_insert_with(Vec::new);
      for path in denied {
        let path = path.to_string_lossy().into_owned();
        if !deny_write.contains(&path) {
          deny_write.push(path);
        }
      }
    }

    Ok(options)
  }

  /// Warns, once per rule, when sandbox `id`'s grant asks for permissions
  /// the app itself doesn't have.
  fn warn_wider_grant(&self, id: SandboxId) -> Result<(), JsErrorBox> {
    let (matcher, rule) = self.config.rules.get_index(id.0).unwrap();
    if self.warned_grants.lock().insert(id) {
      let grant = extension_grant_permissions_options(&rule.permissions)
        .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
      let (_, ungranted) = self
        .app_options
        .intersect_requested(&grant, self.desc_parser.as_ref())
        .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
      if !ungranted.is_empty() {
        let mut warning = format!(
          "isolate[\"{matcher}\"] grants permissions the app itself doesn't have. A sandbox never gets more than the app, so using them will be denied:"
        );
        for permission in &ungranted {
          match &permission.entry {
            Some(entry) => {
              warning.push_str(&format!("\n  {} \"{entry}\"", permission.name))
            }
            None => warning.push_str(&format!("\n  {}", permission.name)),
          }
        }
        log::warn!("{} {}", crate::colors::yellow("Warning"), warning);
      }
    }
    Ok(())
  }

  /// What a worker of sandbox `id` loads the sandbox's own local modules
  /// with when the app's graph doesn't hold them (a worker the sandbox
  /// starts, or a module it imports by a computed path): its permissions,
  /// plus reading its own folders, still chained to the app's. `None` for a
  /// rule that isn't a folder: its own modules then need its own grant.
  pub fn own_code_permissions(
    &self,
    id: SandboxId,
    sandbox: &PermissionsContainer,
  ) -> Result<Option<PermissionsContainer>, JsErrorBox> {
    let Some(folder) = self.classifier.canonical_folder(id, &self.sys) else {
      return Ok(None);
    };
    let folders = [folder];
    let Some(app) = sandbox.app_permissions() else {
      return Ok(None);
    };
    let mut options = self.worker_options(id)?;
    match &mut options.allow_read {
      Some(list) if list.is_empty() => {}
      Some(list) => {
        list.extend(folders.iter().map(|f| f.to_string_lossy().into_owned()))
      }
      None => {
        options.allow_read = Some(
          folders
            .iter()
            .map(|folder| folder.to_string_lossy().into_owned())
            .collect(),
        )
      }
    }
    let permissions =
      Permissions::from_options(self.desc_parser.as_ref(), &options)
        .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
    // Imports are checked by where the file really is, so a link in the
    // folder reads nothing outside it.
    Ok(Some(
      self.with_manifest_narrowing(
        id,
        PermissionsContainer::new(self.desc_parser.clone(), permissions)
          .with_import_symlinks_resolved()
          .chained_to(app),
      )?,
    ))
  }

  /// The folder of each folder rule, with symlinks resolved, by matcher.
  pub fn own_folders(&self) -> Vec<(String, PathBuf)> {
    (0..self.config.rules.len())
      .map(SandboxId)
      .filter_map(|id| {
        let folder = self.classifier.canonical_folder(id, &self.sys)?;
        Some((self.matcher(id).to_string(), folder))
      })
      .collect()
  }

  /// Errors if a rule grants write access to the folder that holds the
  /// app's ende.json (or to everything): the sandbox could then rewrite the
  /// app around the protected paths. Nor may a grant hold what
  /// [`Self::check_writable`] refuses (rule B). Keeps what it was checked
  /// against, for the roots the app passes into sandboxes later
  /// ([`Self::check_write_root`]).
  pub fn check_write_grants(
    &self,
    project_root: &std::path::Path,
    extension_folders: &[(String, PathBuf)],
    task_paths: &[(String, PathBuf)],
  ) -> Result<(), JsErrorBox> {
    let context = self.write_context.get_or_init(|| WriteContext {
      project_root: real_path(project_root)
        .unwrap_or_else(|| project_root.to_path_buf()),
      extension_folders: extension_folders.to_vec(),
      task_paths: task_paths
        .iter()
        .map(|(task, path)| {
          (
            task.clone(),
            real_path(path).unwrap_or_else(|| path.clone()),
          )
        })
        .collect(),
    });
    for (matcher, rule) in &self.config.rules {
      let grant = extension_grant_permissions_options(&rule.permissions)
        .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
      let holds_root = match &grant.allow_write {
        None => false,
        Some(list) if list.is_empty() => true,
        Some(list) => list.iter().any(|entry| {
          let entry = std::path::Path::new(entry);
          let entry = real_path(entry).unwrap_or_else(|| entry.to_path_buf());
          context.project_root.starts_with(entry)
        }),
      };
      if holds_root {
        return Err(JsErrorBox::type_error(format!(
          "isolate[\"{matcher}\"] grants write access to the folder that holds ende.json, or above it (or to everything). A sandbox could then rewrite the app; grant only the folders it writes, like \"./out\"."
        )));
      }
    }
    for (matcher, writable) in self.write_grant_paths() {
      self.check_writable(context, &matcher, &writable, WriteAccess::Grant)?;
    }
    Ok(())
  }

  /// Rule B for a folder that sandbox `matcher` may write (`writable`, with
  /// symlinks resolved), by a write grant or through a write root: it may
  /// not overlap, either way, a script a task runs, what configures or pins
  /// the app (its protected paths), or the folder of another sandbox or of
  /// an extension. (The project's folder, and the app's modules, are
  /// checked by the callers.)
  fn check_writable(
    &self,
    context: &WriteContext,
    matcher: &str,
    writable: &std::path::Path,
    access: WriteAccess,
  ) -> Result<(), JsErrorBox> {
    let within = ende_runtime::ende_permissions::path_within;
    let subject = access.subject(matcher, writable);
    let remedy = access.remedy();
    for (task, path) in &context.task_paths {
      if within(path, writable) || within(writable, path) {
        let (noun, narrow) = match access {
          WriteAccess::Grant => (
            "write grant",
            "Move the script out of the granted folder, or narrow the grant",
          ),
          WriteAccess::Root => (
            "write root",
            "Move the script out of the root's folder, or pass a narrower root",
          ),
        };
        return Err(access.error(format!(
          "{subject}, which holds {}, which task \"{task}\" runs; a sandbox's {noun} can't cover a script a task runs. {narrow}",
          path.display()
        )));
      }
    }
    // Nor may it overlap, either way, what configures or pins the app, or
    // the folder of another sandbox or of an extension.
    let protected = self
      .protected_paths
      .iter()
      .map(|path| real_path(path).unwrap_or_else(|| path.clone()))
      .collect::<Vec<_>>();
    if let Some(path) = protected.iter().find(|path| within(path, writable)) {
      return Err(access.error(format!(
        "{subject}, which holds {}, a config file or lockfile Ende uses (or its import map, vendor folder, node_modules or module cache); {remedy}",
        path.display()
      )));
    }
    if let Some(path) = protected.iter().find(|path| within(writable, path)) {
      return Err(access.error(format!(
        "{subject}, which is inside {}, where the app keeps its config, lockfile, import map, vendor folder, node_modules or module cache; {remedy}",
        path.display()
      )));
    }
    let own_folders = self.own_folders();
    let others = own_folders
      .iter()
      .filter(|(other, _)| other != matcher)
      .map(|(other, folder)| (format!("isolate[\"{other}\"]"), folder))
      .chain(
        context
          .extension_folders
          .iter()
          .map(|(name, folder)| (format!("extension \"{name}\""), folder)),
      );
    for (other, folder) in others {
      if within(folder, writable) || within(writable, folder) {
        return Err(access.error(format!(
          "{subject}, which overlaps {}, the folder of {other}; {remedy}",
          folder.display()
        )));
      }
    }
    Ok(())
  }

  /// Rule B for a write root on `folder` that the app (or an enclosing
  /// sandbox) passes into the sandbox of `rule`, checked as it is
  /// transferred: it may hold no more than a write grant may (see
  /// [`Self::check_write_grants`]), the project's folder and the app's
  /// modules included. A read-only root isn't checked. (A refinement of
  /// decision 3: a root carries its opener's authority, but never over the
  /// app's code or config, so that what a sandbox writes through it can't
  /// run with the app's authority on a later run.)
  pub fn check_write_root(
    &self,
    rule: &str,
    folder: &std::path::Path,
  ) -> Result<(), JsErrorBox> {
    let id = self.id_of(rule)?;
    let matcher = self.matcher(id).to_string();
    let access = WriteAccess::Root;
    let writable = real_path(folder).unwrap_or_else(|| folder.to_path_buf());
    let Some(context) = self.write_context.get() else {
      return Err(access.error(format!(
        "{}, which can't be checked before the app's write grants are; pass it a read-only root",
        access.subject(&matcher, &writable)
      )));
    };
    if context.project_root.starts_with(&writable) {
      return Err(access.error(format!(
        "{}, which is the folder that holds ende.json, or above it. A sandbox could then rewrite the app; pass it a root on only the folders it writes, like \"./out\", or a read-only root",
        access.subject(&matcher, &writable)
      )));
    }
    self.check_writable(context, &matcher, &writable, access)?;
    let graph = self.main_graph.graph();
    self
      .check_writable_against_graph(&graph, &matcher, id, &writable, access)?;
    self.check_holds_no_code(&matcher, id, &writable, access)
  }

  /// What each rule's write grant names, as written (absolute).
  pub fn write_grant_entries(&self) -> Vec<(String, PathBuf)> {
    let mut entries = Vec::new();
    for (matcher, rule) in &self.config.rules {
      let Ok(grant) = extension_grant_permissions_options(&rule.permissions)
      else {
        continue;
      };
      for entry in grant.allow_write.iter().flatten() {
        entries.push((matcher.clone(), PathBuf::from(entry)));
      }
    }
    entries
  }

  /// What each rule's write grant covers, with symlinks resolved. Every
  /// grant is scoped (see [`Self::check_write_grants`]).
  pub fn write_grant_paths(&self) -> Vec<(String, PathBuf)> {
    let mut paths = Vec::new();
    for (matcher, rule) in &self.config.rules {
      let Ok(grant) = extension_grant_permissions_options(&rule.permissions)
      else {
        continue;
      };
      for entry in grant.allow_write.iter().flatten() {
        let entry = std::path::Path::new(entry);
        paths.push((
          matcher.clone(),
          real_path(entry).unwrap_or_else(|| entry.to_path_buf()),
        ));
      }
    }
    paths
  }

  /// Errors if a rule may write where a local module of the app's graph
  /// lives (other than its own sandbox's): the module could then be
  /// rewritten. Checked once the app's static graph is in, before it runs.
  pub fn check_write_grants_against_graph(
    &self,
    graph: &ModuleGraph,
  ) -> Result<(), JsErrorBox> {
    for (matcher, folder) in self.write_grant_paths() {
      let id = self.id_of(&matcher)?;
      self.check_writable_against_graph(
        graph,
        &matcher,
        id,
        &folder,
        WriteAccess::Grant,
      )?;
    }
    self
      .grants_hold_no_code
      .get_or_init(|| {
        for (matcher, folder) in self.write_grant_paths() {
          let id = self.id_of(&matcher).map_err(|err| err.to_string())?;
          self
            .check_holds_no_code(&matcher, id, &folder, WriteAccess::Grant)
            .map_err(|err| err.to_string())?;
        }
        Ok(())
      })
      .clone()
      .map_err(JsErrorBox::type_error)
  }

  /// Rule B (decided 2026-11-28): sandbox `id` (`matcher`) may not write
  /// `folder` if it holds, at any depth, a file Ende could load as code (by
  /// its extension, see [`is_code_file`]) outside the sandbox's own folder:
  /// what it wrote there could run with the app's authority on a later run
  /// (another entry point, a test, a module reached only by a computed
  /// import), which the in-process fence can't see. A link to a folder, or
  /// an entry that can't be read, refuses too.
  fn check_holds_no_code(
    &self,
    matcher: &str,
    id: SandboxId,
    folder: &std::path::Path,
    access: WriteAccess,
  ) -> Result<(), JsErrorBox> {
    let own = self.classifier.canonical_folder(id, &self.sys);
    let Some(found) = code_in_folder(folder, own.as_deref()) else {
      return Ok(());
    };
    let subject = access.subject(matcher, folder);
    let remedy = access.remedy();
    Err(access.error(match found {
      CodeFound::Code(path) => format!(
        "{subject}, which holds {}, a file Ende could load as code (another entry point, a test or a module a later run starts with the app's permissions); {remedy}",
        path.display()
      ),
      CodeFound::Opaque(path) => format!(
        "{subject}, which holds {}, a link to a folder or an entry Ende can't read, so it can't tell whether the folder holds code; {remedy}",
        path.display()
      ),
      CodeFound::Special(path) => format!(
        "{subject}, which holds {}, a FIFO, socket or device, which Ende doesn't open, so it can't tell whether the folder holds code; {remedy}",
        path.display()
      ),
    }))
  }

  /// Rule B against `graph`: sandbox `id` (`matcher`) may not write
  /// `folder` if it holds a local module of the graph that isn't its own.
  fn check_writable_against_graph(
    &self,
    graph: &ModuleGraph,
    matcher: &str,
    id: SandboxId,
    folder: &std::path::Path,
    access: WriteAccess,
  ) -> Result<(), JsErrorBox> {
    for module in graph.modules() {
      let specifier = module.specifier();
      if specifier.scheme() != "file" {
        continue;
      }
      // The paths classification already resolved (as written, then with
      // symlinks resolved when that differs).
      let Some(real) = self.cached_paths(specifier).pop() else {
        continue;
      };
      if real.starts_with(folder) && !self.is_own(id, graph, specifier) {
        return Err(access.error(format!(
          "{}, which holds the app's module {}; {}",
          access.subject(matcher, folder),
          real.display(),
          access.remedy()
        )));
      }
    }
    Ok(())
  }
}

/// What [`code_in_folder`] found.
enum CodeFound {
  Code(PathBuf),
  /// A link to a folder, or an entry that can't be read.
  Opaque(PathBuf),
  /// A FIFO, a socket or a device: never opened to look into it.
  Special(PathBuf),
}

/// Whether Ende could load the file at `path` as a module, by its
/// extension (`ende_permissions::is_code_file_name`: the list the labelled
/// write guard refuses outside a sandbox's own folder too).
fn is_code_file(path: &std::path::Path) -> bool {
  ende_runtime::ende_permissions::is_code_file_name(path)
}

/// Whether the regular file at `path` (with `metadata`) is a script or a
/// program a later run or the user could start, whatever its name (decided
/// 2026-11-28): it starts with `#!`, or with the magic of a native binary
/// (Mach-O and its fat header, ELF, PE's `MZ`; only the first four bytes are
/// read), or on Unix has an executable bit (Windows has none). `Err` when it
/// can't be read, which refuses. Only ever called for an entry that was a
/// regular file; one swapped for something else since is refused once open.
/// Why [`is_script`] can't tell.
#[derive(Debug)]
enum ScriptRefused {
  /// The file can't be opened or read.
  Unreadable,
  /// Once opened, it isn't a regular file (swapped since its entry was
  /// read): a FIFO, a socket or a device.
  Special,
}

fn is_script(
  path: &std::path::Path,
  metadata: &std::fs::Metadata,
) -> Result<bool, ScriptRefused> {
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o111 != 0 {
      return Ok(true);
    }
  }
  #[cfg(not(unix))]
  let _ = metadata;
  use std::io::Read;
  let mut start = [0u8; 4];
  // Opened without blocking, and its type checked again on the open file:
  // something outside Ende may have swapped a FIFO in since the entry's
  // type was read. (Windows has no FIFOs a plain open would block on, so it
  // opens as usual and checks the type the same way.)
  let mut options = std::fs::OpenOptions::new();
  options.read(true);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(libc::O_NONBLOCK);
  }
  let mut file = options.open(path).map_err(|_| ScriptRefused::Unreadable)?;
  match file.metadata() {
    Ok(opened) if opened.is_file() => {}
    Ok(_) => return Err(ScriptRefused::Special),
    Err(_) => return Err(ScriptRefused::Unreadable),
  }
  let mut read = 0;
  while read < start.len() {
    match file.read(&mut start[read..]) {
      Ok(0) => break,
      Ok(n) => read += n,
      Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
      Err(_) => return Err(ScriptRefused::Unreadable),
    }
  }
  let start = &start[..read];
  const MAGIC: [&[u8]; 9] = [
    // Mach-O, 32 and 64 bits, either byte order, and the fat header
    &[0xfe, 0xed, 0xfa, 0xce],
    &[0xfe, 0xed, 0xfa, 0xcf],
    &[0xce, 0xfa, 0xed, 0xfe],
    &[0xcf, 0xfa, 0xed, 0xfe],
    &[0xca, 0xfe, 0xba, 0xbe],
    &[0xca, 0xfe, 0xba, 0xbf],
    // ELF
    &[0x7f, b'E', b'L', b'F'],
    // PE
    b"MZ",
    b"#!",
  ];
  Ok(MAGIC.iter().any(|magic| start.starts_with(magic)))
}

/// The first code file (see [`is_code_file`] and [`is_script`]) in `folder`
/// at any depth,
/// leaving out `own` (a sandbox's own folder, with symlinks resolved), or
/// the first entry it can't look into. `None` for a folder that doesn't
/// exist (yet), or isn't a folder.
fn code_in_folder(
  folder: &std::path::Path,
  own: Option<&std::path::Path>,
) -> Option<CodeFound> {
  let start = real_path(folder).unwrap_or_else(|| folder.to_path_buf());
  if own.is_some_and(|own| start.starts_with(own)) {
    return None;
  }
  if !std::fs::symlink_metadata(&start).is_ok_and(|m| m.is_dir()) {
    return None;
  }
  let mut pending = vec![start];
  while let Some(dir) = pending.pop() {
    let Ok(entries) = std::fs::read_dir(&dir) else {
      return Some(CodeFound::Opaque(dir));
    };
    let Ok(mut entries) = entries.collect::<Result<Vec<_>, _>>() else {
      return Some(CodeFound::Opaque(dir));
    };
    // By name, so the entry a refusal names is the same on every file system
    // (APFS lists folders sorted, ext4 doesn't). (Ende only.)
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
      let path = entry.path();
      if own.is_some_and(|own| path.starts_with(own)) {
        continue;
      }
      let Ok(kind) = entry.file_type() else {
        return Some(CodeFound::Opaque(path));
      };
      if kind.is_symlink() {
        let Some(target) = real_path(&path) else {
          return Some(CodeFound::Opaque(path));
        };
        match std::fs::metadata(&target) {
          Ok(metadata) if metadata.is_dir() => {
            return Some(CodeFound::Opaque(path));
          }
          Ok(metadata) if !metadata.is_file() => {
            return Some(CodeFound::Special(path));
          }
          Ok(_) if is_code_file(&path) || is_code_file(&target) => {
            return Some(CodeFound::Code(path));
          }
          Ok(metadata) => match is_script(&target, &metadata) {
            Ok(true) => return Some(CodeFound::Code(path)),
            Ok(false) => {}
            Err(ScriptRefused::Special) => {
              return Some(CodeFound::Special(path));
            }
            Err(ScriptRefused::Unreadable) => {
              return Some(CodeFound::Opaque(path));
            }
          },
          Err(_) => return Some(CodeFound::Opaque(path)),
        }
      } else if kind.is_dir() {
        pending.push(path);
      } else if !kind.is_file() {
        // The entry's own type, not followed: nothing but a regular file is
        // opened.
        return Some(CodeFound::Special(path));
      } else if is_code_file(&path) {
        return Some(CodeFound::Code(path));
      } else {
        let Ok(metadata) = entry.metadata() else {
          return Some(CodeFound::Opaque(path));
        };
        match is_script(&path, &metadata) {
          Ok(true) => return Some(CodeFound::Code(path)),
          Ok(false) => {}
          Err(ScriptRefused::Special) => {
            return Some(CodeFound::Special(path));
          }
          Err(ScriptRefused::Unreadable) => {
            return Some(CodeFound::Opaque(path));
          }
        }
      }
    }
  }
  None
}

/// What rule B was first checked against (see
/// [`SandboxRegistry::check_write_grants`]), with symlinks resolved.
struct WriteContext {
  project_root: PathBuf,
  extension_folders: Vec<(String, PathBuf)>,
  task_paths: Vec<(String, PathBuf)>,
}

/// How a sandbox may write a folder, for rule B's wording: by its write
/// grant, or through a write root it is passed.
#[derive(Clone, Copy)]
enum WriteAccess {
  Grant,
  Root,
}

impl WriteAccess {
  fn subject(self, matcher: &str, folder: &std::path::Path) -> String {
    match self {
      Self::Grant => {
        format!("isolate[\"{matcher}\"] may write {}", folder.display())
      }
      Self::Root => format!(
        "isolate[\"{matcher}\"] may write {} through the Ende.Root it is passed",
        folder.display()
      ),
    }
  }

  fn remedy(self) -> &'static str {
    match self {
      Self::Grant => "grant a folder of data instead",
      Self::Root => {
        "pass it a root on a folder of data instead, or a read-only root"
      }
    }
  }

  /// A grant's error is a config error when the app starts; a root's is a
  /// denial when it is passed.
  fn error(self, message: String) -> JsErrorBox {
    match self {
      Self::Grant => JsErrorBox::type_error(message),
      Self::Root => JsErrorBox::new("NotCapable", message),
    }
  }
}

/// `path` with symlinks resolved in the part of it that exists.
fn real_path(path: &std::path::Path) -> Option<PathBuf> {
  crate::util::fs::canonicalize_path_maybe_not_exists(path).ok()
}

/// Why export `name` of kind `kind` can't cross, if it can't. A `then`
/// export never does: it would make the module's namespace look like a
/// promise to whoever imports it.
pub(super) fn unsupported_export(
  name: &str,
  kind: &super::exports::ExportKind,
) -> Option<&'static str> {
  if name == "then" {
    return Some(THEN_EXPORT);
  }
  kind.unsupported()
}

const THEN_EXPORT: &str =
  "a then export, which would make the module look like a promise";

/// Why an export of kind `kind` can't be imported from a `"lazy": true`
/// rule, if it can't: the worker starts at the first call, so each binding
/// must be a function the proxy can stand in for before the sandbox runs.
/// (Ende only.)
pub(super) fn lazy_refused(
  kind: &super::exports::ExportKind,
) -> Option<&'static str> {
  use super::exports::ExportKind;
  match kind {
    ExportKind::Function => None,
    ExportKind::Class => Some("a class"),
    ExportKind::Value => Some("a constant"),
    ExportKind::Mutable => Some("a let or var binding"),
    ExportKind::Unknown => {
      Some("an export whose kind shows only when the sandbox runs")
    }
  }
}

/// `what` for an export the source doesn't show (an `export *` of a module
/// whose exports couldn't be read).
const LAZY_UNREAD: &str =
  "an export the source doesn't show, which could be anything";

/// Why `name` can't be imported from `entry`, a module of the sandbox of
/// `isolate[rule]`, which has `"lazy": true`: it is `what`. `all`: the
/// import is a namespace or dynamic one, which takes every export. Shared by
/// running, `ende check` and the editor. (Ende only.)
pub(super) fn lazy_refusal_message(
  rule: &str,
  entry: &str,
  name: &str,
  what: &str,
  all: bool,
) -> String {
  let all = if all {
    ". A namespace or dynamic import takes every export of the entry, and with \"lazy\" every one must be a function"
  } else {
    ""
  };
  format!(
    "Cannot import \"{name}\" from \"{entry}\": it is {what}, and isolate[\"{rule}\"] has \"lazy\": true, which starts its worker at the first call and so can only give functions{all}. Drop \"lazy\" from the rule or import only functions from it"
  )
}

/// The scheme of the module a sandbox's harness loads an entry through:
/// it re-exports the entry's namespace as `ns`, so a `then` export in the
/// entry can't make the import look like a promise and hang it.
pub const ENTRY_SCHEME: &str = "isolate-entry";

/// The entry an `isolate-entry:` specifier names.
pub fn parse_entry_specifier(
  specifier: &ModuleSpecifier,
) -> Result<ModuleSpecifier, JsErrorBox> {
  percent_encoding::percent_decode_str(specifier.path())
    .decode_utf8()
    .ok()
    .and_then(|entry| ModuleSpecifier::parse(&entry).ok())
    .ok_or_else(|| {
      JsErrorBox::type_error(format!("Invalid module \"{specifier}\""))
    })
}

/// The code of an `isolate-entry:` module for `entry`.
pub fn entry_module_code(entry: &ModuleSpecifier) -> String {
  format!("export * as ns from {};\n", js_string(entry.as_str()))
}

fn cannot_import(
  rule: &str,
  entry: &ModuleSpecifier,
  name: &str,
  what: &str,
) -> JsErrorBox {
  JsErrorBox::type_error(cannot_import_message(
    rule,
    entry.as_str(),
    name,
    what,
  ))
}

/// Why `name` can't be imported from `entry`, a module of the sandbox of
/// `isolate[rule]`: it is `what`. Shared by running, `ende check` and the
/// editor.
pub(super) fn cannot_import_message(
  rule: &str,
  entry: &str,
  name: &str,
  what: &str,
) -> String {
  format!(
    "Cannot import \"{name}\" from \"{entry}\": it is {what}, which can't leave the sandbox of isolate[\"{rule}\"]. A sandboxed package can only export functions and classes (called async, through handles) and constants"
  )
}

/// Starts sandbox workers for the main thread (see
/// [`SandboxWorkerProvider`]).
pub struct CliSandboxWorkerProvider(pub Arc<SandboxRegistry>);

impl SandboxWorkerProvider for CliSandboxWorkerProvider {
  fn check_write_root(
    &self,
    rule: &str,
    folder: &std::path::Path,
  ) -> Result<(), JsErrorBox> {
    self.0.check_write_root(rule, folder)
  }

  fn worker_spec(&self, rule: &str) -> Result<SandboxWorkerSpec, JsErrorBox> {
    let registry = &self.0;
    let id = registry.id_of(rule)?;
    let options = registry.worker_options(id)?;
    registry.warn_wider_grant(id)?;
    let permissions =
      Permissions::from_options(registry.desc_parser.as_ref(), &options)
        .map_err(|err| JsErrorBox::type_error(err.to_string()))?;
    Ok(SandboxWorkerSpec {
      main_module: registry.harness_url(id),
      // Imports are checked by where the file really is (see
      // `SandboxRegistry::is_own`).
      permissions: registry.with_manifest_narrowing(
        id,
        PermissionsContainer::new(registry.desc_parser.clone(), permissions)
          .with_import_symlinks_resolved(),
      )?,
    })
  }
}

/// The specifier of the proxy module for `entry`, asked for `requested`.
/// Importers that ask for the same exports share one; the functions and
/// constants they get are the same either way (see `runtime/js/11_workers.js`).
pub fn proxy_specifier(
  entry: &ModuleSpecifier,
  requested: &Requested,
) -> ModuleSpecifier {
  let payload = serde_json::json!({
    "entry": entry.as_str(),
    "names": requested.names,
    "all": requested.all,
  });
  let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
    .encode(serde_json::to_vec(&payload).unwrap());
  ModuleSpecifier::parse(&format!("{ISOLATE_SCHEME}:{encoded}")).unwrap()
}

/// The entry and the request a proxy specifier names. The app may write
/// one itself: the entry must then still be a sandboxed module.
pub fn parse_proxy_specifier(
  specifier: &ModuleSpecifier,
) -> Result<(ModuleSpecifier, Requested), JsErrorBox> {
  let invalid =
    || JsErrorBox::type_error(format!("Invalid module \"{specifier}\""));
  let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
    .decode(specifier.path())
    .map_err(|_| invalid())?;
  let payload: serde_json::Value =
    serde_json::from_slice(&bytes).map_err(|_| invalid())?;
  let entry = payload
    .get("entry")
    .and_then(|entry| entry.as_str())
    .and_then(|entry| ModuleSpecifier::parse(entry).ok())
    .ok_or_else(invalid)?;
  let names = payload
    .get("names")
    .and_then(|names| names.as_array())
    .ok_or_else(invalid)?
    .iter()
    .map(|name| name.as_str().map(String::from).ok_or_else(invalid))
    .collect::<Result<_, _>>()?;
  let all = payload
    .get("all")
    .and_then(|all| all.as_bool())
    .ok_or_else(invalid)?;
  Ok((entry, Requested { names, all }))
}

fn js_string(value: &str) -> String {
  serde_json::to_string(value).unwrap()
}

/// The proxy module: starts the sandbox (once), then binds each export.
/// `sync`: the rule's `"sync"`, so its calls block and return values.
/// `lazy`: the rule's `"lazy"`, so the worker starts at the first call.
fn proxy_module_code(
  rule: &str,
  entry: &ModuleSpecifier,
  named: &[String],
  implicit: &[String],
  sync: bool,
  lazy: bool,
) -> String {
  let list = |names: &[String]| serde_json::to_string(names).unwrap();
  let mut code = format!(
    "const {{ start }} = globalThis.Ende[globalThis.Ende.internal].sandboxes;\nconst bindings = await start({}, {}, {}, {}, {sync}, {lazy});\n",
    js_string(rule),
    js_string(entry.as_str()),
    list(named),
    list(implicit),
  );
  for (index, name) in named.iter().chain(implicit).enumerate() {
    code.push_str(&format!(
      "const b{index} = bindings[{index}];\nexport {{ b{index} as {} }};\n",
      js_string(name)
    ));
  }
  code
}

/// The main module of a sandbox's worker: it serves the app's requests
/// (see `serve` in `runtime/js/11_workers.js`), loading an entry when the
/// app first imports it and reporting each export: a function or class (as
/// a handle), a constant (snapshotted here) or something that can't cross,
/// with why. It runs in the sandbox's own realm, so sandboxed code can
/// tamper with it, but only to its own detriment: the app only ever
/// receives structured-cloned data and handles.
const HARNESS: &str = r#"const { serve } = globalThis.Ende[globalThis.Ende.internal].sandboxes;
// Through a module that re-exports the entry's namespace as `ns`: awaiting
// the namespace itself would call a `then` it exports.
serve(__ENDE_RULE__, (entry) => import("isolate-entry:" + encodeURIComponent(entry)));
"#;

#[cfg(test)]
mod test {
  use super::*;

  #[test]
  fn code_files_are_told_by_extension_in_any_case() {
    for name in [
      "a.ts", "a.TSX", "a.mts", "a.cts", "a.d.ts", "a.js", "a.JSX", "a.mjs",
      "a.cjs", "a.json", "a.jsonc", "a.wasm", "a.ts.", "a.js ",
    ] {
      assert!(is_code_file(std::path::Path::new(name)), "{name}");
    }
    for name in ["a.txt", "a.csv", "a.css", "a.md", "a.json5", "a.map", "a"] {
      assert!(!is_code_file(std::path::Path::new(name)), "{name}");
    }
  }

  #[test]
  fn a_folder_holding_code_is_found_outside_the_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = real_path(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("data").join("deep")).unwrap();
    std::fs::write(root.join("data").join("a.txt"), "a").unwrap();
    assert!(code_in_folder(&root.join("data"), None).is_none());
    std::fs::write(root.join("data").join("deep").join("x.MJS"), "").unwrap();
    assert!(matches!(
      code_in_folder(&root.join("data"), None),
      Some(CodeFound::Code(path)) if path.ends_with("x.MJS")
    ));
    // A sandbox's own folder doesn't count, inside the folder or as it.
    let own = root.join("data").join("deep");
    assert!(code_in_folder(&root.join("data"), Some(&own)).is_none());
    assert!(code_in_folder(&own, Some(&own)).is_none());
    // A folder that doesn't exist yet holds nothing.
    assert!(code_in_folder(&root.join("missing"), None).is_none());
    // A binary under any name is told by its magic; so is a script.
    for (name, start) in [
      ("macho", &[0xcf, 0xfa, 0xed, 0xfe][..]),
      ("macho32", &[0xfe, 0xed, 0xfa, 0xce][..]),
      ("fat", &[0xca, 0xfe, 0xba, 0xbe][..]),
      ("elf", &[0x7f, b'E', b'L', b'F'][..]),
      ("pe", &b"MZ\x90\x00"[..]),
      ("script", &b"#!/bin/sh\n"[..]),
    ] {
      let folder = root.join(format!("bin_{name}"));
      std::fs::create_dir_all(&folder).unwrap();
      std::fs::write(folder.join("blob"), start).unwrap();
      assert!(
        matches!(code_in_folder(&folder, None), Some(CodeFound::Code(_))),
        "{name}"
      );
    }
    let folder = root.join("short");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("one"), "M").unwrap();
    assert!(code_in_folder(&folder, None).is_none());
    #[cfg(unix)]
    {
      // A FIFO swapped in after the entry's type was read: opened without
      // blocking, and refused once the open file's type shows it.
      let swapped = root.join("swapped");
      let status = std::process::Command::new("mkfifo")
        .arg(&swapped)
        .status()
        .unwrap();
      assert!(status.success());
      let regular = std::fs::metadata(root.join("data").join("a.txt")).unwrap();
      let (done, check) = std::sync::mpsc::channel();
      std::thread::spawn(move || {
        let _ = done.send(matches!(
          is_script(&swapped, &regular),
          Err(ScriptRefused::Special)
        ));
      });
      assert_eq!(
        check.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(true),
        "a FIFO opened by the scan must not block it, and must refuse"
      );
      // A FIFO is refused by its type, never opened (that would block).
      let fifo_folder = root.join("fifo");
      std::fs::create_dir_all(&fifo_folder).unwrap();
      let status = std::process::Command::new("mkfifo")
        .arg(fifo_folder.join("pipe"))
        .status()
        .unwrap();
      assert!(status.success());
      assert!(matches!(
        code_in_folder(&fifo_folder, None),
        Some(CodeFound::Special(_))
      ));
      std::fs::create_dir_all(root.join("plain")).unwrap();
      std::os::unix::fs::symlink(
        root.join("data"),
        root.join("plain").join("l"),
      )
      .unwrap();
      assert!(matches!(
        code_in_folder(&root.join("plain"), None),
        Some(CodeFound::Opaque(_))
      ));
    }
    #[cfg(windows)]
    {
      // A junction is a link to a folder, refused as a symlink to one is
      // (`mklink /J`: std has no call for one). This pins what std already
      // does: its `is_symlink` counts a junction, and not as a folder.
      std::fs::create_dir_all(root.join("plain")).unwrap();
      let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(root.join("plain").join("j"))
        .arg(root.join("data"))
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
      assert!(status.success());
      assert!(matches!(
        code_in_folder(&root.join("plain"), None),
        Some(CodeFound::Opaque(path)) if path.ends_with("j")
      ));
    }
  }

  #[test]
  fn proxy_specifiers_round_trip() {
    let entry =
      ModuleSpecifier::parse("https://jsr.io/@std/csv/1.0.0/mod.ts?x=1#y")
        .unwrap();
    let requested = Requested {
      names: ["default".to_string(), "a-b".to_string()].into(),
      all: true,
    };
    let specifier = proxy_specifier(&entry, &requested);
    assert_eq!(specifier.scheme(), ISOLATE_SCHEME);
    assert_eq!(
      parse_proxy_specifier(&specifier).unwrap(),
      (entry, requested)
    );
    let bad = ModuleSpecifier::parse("isolate:not-json").unwrap();
    assert!(parse_proxy_specifier(&bad).is_err());
  }

  #[test]
  fn proxy_code_binds_named_then_implicit_exports() {
    let entry = ModuleSpecifier::parse("file:///app/vendor/a/mod.ts").unwrap();
    let code = proxy_module_code(
      "./vendor/a/",
      &entry,
      &["default".to_string()],
      &["parse".to_string()],
      false,
      false,
    );
    assert_eq!(
      code,
      "const { start } = globalThis.Ende[globalThis.Ende.internal].sandboxes;\nconst bindings = await start(\"./vendor/a/\", \"file:///app/vendor/a/mod.ts\", [\"default\"], [\"parse\"], false, false);\nconst b0 = bindings[0];\nexport { b0 as \"default\" };\nconst b1 = bindings[1];\nexport { b1 as \"parse\" };\n"
    );
    let code = proxy_module_code("./vendor/a/", &entry, &[], &[], true, true);
    assert!(code.contains("[], [], true, true);\n"), "{code}");
  }
}
