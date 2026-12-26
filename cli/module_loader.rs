// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::str;
use std::sync::Arc;
use std::sync::atomic::AtomicU16;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use deno_ast::MediaType;
use deno_error::JsErrorBox;
use deno_error::JsErrorClass;
use deno_graph::GraphKind;
use deno_graph::ModuleGraph;
use deno_graph::WalkOptions;
use deno_path_util::PathToUrlError;
use deno_path_util::resolve_url_or_path;
use ende_cache_dir::file_fetcher::FetchLocalOptions;
use ende_core::ModuleLoadOptions;
use ende_core::ModuleLoadReferrer;
use ende_core::ModuleLoader;
use ende_core::ModuleResolutionError;
use ende_core::ModuleSource;
use ende_core::ModuleSourceCode;
use ende_core::ModuleSpecifier;
use ende_core::ModuleType;
use ende_core::RequestedModuleType;
use ende_core::SourceCodeCacheInfo;
use ende_core::anyhow::Context as _;
use ende_core::anyhow::bail;
use ende_core::error::AnyError;
use ende_core::error::ModuleLoaderError;
use ende_core::futures::StreamExt;
use ende_core::futures::future::FutureExt;
use ende_core::futures::io::BufReader;
use ende_core::futures::stream::FuturesOrdered;
use ende_core::parking_lot::Mutex;
use ende_core::resolve_url;
use ende_core::serde_json;
use ende_lib::loader::as_ende_resolver_requested_module_type;
use ende_lib::loader::loaded_module_source_to_module_source_code;
use ende_lib::loader::module_type_from_media_and_requested_type;
use ende_lib::util::hash::FastInsecureHasher;
use ende_lib::worker::CreateModuleLoaderResult;
use ende_lib::worker::ModuleLoaderFactory;
use ende_resolver::cache::ParsedSourceCache;
use ende_resolver::file_fetcher::FetchOptions;
use ende_resolver::file_fetcher::FetchPermissionsOptionRef;
use ende_resolver::graph::ResolveWithGraphErrorKind;
use ende_resolver::graph::format_range_with_colors;
use ende_resolver::loader::LoadCodeSourceError;
use ende_resolver::loader::LoadPreparedModuleError;
use ende_resolver::loader::LoadedModule;
use ende_resolver::loader::LoadedModuleOrAsset;
use ende_runtime::code_cache;
use ende_runtime::ende_permissions::CheckSpecifierKind;
use ende_runtime::ende_permissions::PermissionCheckError;
use ende_runtime::ende_permissions::PermissionsContainer;
use ende_runtime::ende_permissions::ProjectFolder;
use ende_runtime::ende_web::Blob;
use ende_runtime::tokio_util::create_basic_runtime;
use eszip::EszipV2;
use rustc_hash::FxHashSet;
use sys_traits::FsMetadata;
use sys_traits::FsMetadataValue;
use tokio_util::compat::TokioAsyncReadCompatExt;

use crate::args::CliLockfile;
use crate::args::CliOptions;
use crate::args::EndeSubcommand;
use crate::args::TsTypeLib;
use crate::args::jsr_url;
use crate::cache::CodeCache;
use crate::extensions::EXTENSION_SCHEME;
use crate::extensions::ExtensionRegistry;
use crate::file_fetcher::CliFileFetcher;
use crate::graph_container::MainModuleGraphContainer;
use crate::graph_container::ModuleGraphContainer;
use crate::graph_container::ModuleGraphUpdatePermit;
use crate::graph_util::BuildGraphOptions;
use crate::graph_util::BuildGraphRequest;
use crate::graph_util::GraphRootsValidOptions;
use crate::graph_util::ModuleGraphBuilder;
use crate::isolate::ISOLATE_SCHEME;
use crate::isolate::Requested;
use crate::isolate::SandboxId;
use crate::isolate::SandboxRegistry;
use crate::resolver::CliResolver;
use crate::sys::CliSys;
use crate::type_checker::CheckError;
use crate::type_checker::CheckOptions;
use crate::type_checker::TypeChecker;
use crate::util::file_watcher::WatcherCommunicator;
use crate::util::progress_bar::ProgressBar;
use crate::util::text_encoding::code_without_source_map;
use crate::util::text_encoding::source_map_from_code;

mod hot;

pub use hot::HotGraph;
pub use hot::HotGraphUpdate;

pub type CliEmitter = ende_resolver::emit::Emitter<CliSys>;
pub type CliEndeResolverModuleLoader =
  ende_resolver::loader::ModuleLoader<CliSys>;

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum PrepareModuleLoadError {
  #[class(inherit)]
  #[error(transparent)]
  BuildGraph(#[from] crate::graph_util::BuildGraphError),
  #[class(inherit)]
  #[error(transparent)]
  Check(#[from] CheckError),
  #[class(inherit)]
  #[error(transparent)]
  LockfileWrite(#[from] ende_resolver::lockfile::LockfileWriteError),
  #[class(inherit)]
  #[error(transparent)]
  Other(#[from] JsErrorBox),
}

pub struct ModuleLoadPreparer {
  options: Arc<CliOptions>,
  lockfile: Option<Arc<CliLockfile>>,
  module_graph_builder: Arc<ModuleGraphBuilder>,
  progress_bar: ProgressBar,
  type_checker: Arc<TypeChecker>,
}

pub struct PrepareModuleLoadOptions<'a> {
  pub is_dynamic: bool,
  pub lib: TsTypeLib,
  pub permissions: PermissionsContainer,
  pub file_permission_api_name: Option<&'static str>,
  pub ext_overwrite: Option<&'a String>,
  pub allow_unknown_media_types: bool,
  pub allow_sloppy_imports_hints_for_unreferenced_roots: bool,
  /// Whether to skip validating the graph roots. This is useful
  /// for when you want to defer doing this until later (ex. get the
  /// graph back, reload some specifiers in it, then do graph validation).
  pub skip_graph_roots_validation: bool,
  pub file_content_overrides: HashMap<ModuleSpecifier, Arc<[u8]>>,
  /// Per-specifier response header overrides (e.g. `content-type`) applied to
  /// the graph loader. Used to preserve a blob's media type when its content
  /// is supplied out-of-band via `file_content_overrides`.
  pub file_header_overrides: HashMap<ModuleSpecifier, HashMap<String, String>>,
  /// (Ende only.) For a graph of code about to run: imports from outside
  /// this folder need read access (see `DenoGraphLoader::set_project_folder`),
  /// except for the roots when `roots_are_entry_points`.
  pub project_folder: Option<ProjectFolder>,
  /// (Ende only.) Whether the roots were named on the command line.
  pub roots_are_entry_points: bool,
}

impl ModuleLoadPreparer {
  #[allow(clippy::too_many_arguments, reason = "construction")]
  pub fn new(
    options: Arc<CliOptions>,
    lockfile: Option<Arc<CliLockfile>>,
    module_graph_builder: Arc<ModuleGraphBuilder>,
    progress_bar: ProgressBar,
    type_checker: Arc<TypeChecker>,
  ) -> Self {
    Self {
      options,
      lockfile,
      module_graph_builder,
      progress_bar,
      type_checker,
    }
  }

  /// This method must be called for a module or a static importer of that
  /// module before attempting to `load()` it from a `JsRuntime`. It will
  /// populate the graph data in memory with the necessary source code, write
  /// emits where necessary or report any module graph / type checking errors.
  pub async fn prepare_module_load(
    &self,
    graph: &mut ModuleGraph,
    roots: &[ModuleSpecifier],
    options: PrepareModuleLoadOptions<'_>,
  ) -> Result<(), PrepareModuleLoadError> {
    log::debug!("Preparing module load.");
    let PrepareModuleLoadOptions {
      is_dynamic,
      lib,
      permissions,
      file_permission_api_name,
      ext_overwrite,
      allow_unknown_media_types,
      allow_sloppy_imports_hints_for_unreferenced_roots,
      skip_graph_roots_validation,
      file_content_overrides,
      file_header_overrides,
      project_folder,
      roots_are_entry_points,
    } = options;
    let _pb_clear_guard = self.progress_bar.deferred_keep_initialize_alive();

    let mut loader = self
      .module_graph_builder
      .create_graph_loader_with_permissions(
        permissions,
        file_permission_api_name,
      );
    if !file_content_overrides.is_empty() {
      loader.set_file_content_overrides(file_content_overrides);
    }
    for (specifier, headers) in file_header_overrides {
      loader.insert_file_header_override(specifier, headers);
    }
    if let Some(project_folder) = project_folder {
      loader.set_project_folder(
        project_folder,
        if roots_are_entry_points {
          roots.to_vec()
        } else {
          Vec::new()
        },
      );
    }
    if let Some(ext) = ext_overwrite {
      let maybe_content_type = match ext.as_str() {
        "ts" => Some("text/typescript"),
        "tsx" => Some("text/tsx"),
        "js" => Some("text/javascript"),
        "jsx" => Some("text/jsx"),
        _ => None,
      };
      if let Some(content_type) = maybe_content_type {
        for root in roots {
          loader.insert_file_header_override(
            root.clone(),
            std::collections::HashMap::from([(
              "content-type".to_string(),
              content_type.to_string(),
            )]),
          );
        }
      }
    }
    log::debug!("Building module graph.");
    let has_type_checked = !graph.roots.is_empty();

    self
      .module_graph_builder
      .build_graph_roots(
        graph,
        roots.to_vec(),
        BuildGraphOptions {
          is_dynamic,
          loader: Some(&loader),
        },
      )
      .await?;

    if !skip_graph_roots_validation {
      self.graph_roots_valid(
        graph,
        roots,
        GraphRootsValidOptions {
          allow_unknown_media_types,
          allow_unknown_jsr_exports: false,
          allow_sloppy_imports_hints_for_unreferenced_roots,
          // (Ende only.)
          allow_folder_hints: !is_dynamic,
        },
      )?;
    }

    drop(_pb_clear_guard);

    // type check if necessary
    if self.options.type_check_mode().is_true() && !has_type_checked {
      self.type_checker.check(
        // todo(perf): since this is only done the first time the graph is
        // created, we could avoid the clone of the graph here by providing
        // the actual graph on the first run and then getting the Arc<ModuleGraph>
        // back from the return value.
        graph.clone(),
        CheckOptions {
          build_fast_check_graph: true,
          lib,
          reload: self.options.reload_flag(),
          type_check_mode: self.options.type_check_mode(),
        },
      )?;
    }

    // write the lockfile if there is one and do so after type checking
    if let Some(lockfile) = &self.lockfile {
      lockfile.write_if_changed()?;
    }

    log::debug!("Prepared module load.");

    Ok(())
  }

  /// Builds the static module graph of an extension's entry module
  /// (`extension:@scope/name`, see `cli/extensions`) into `graph`, fetching it
  /// with `permissions` and recording it in the lockfile. Unlike
  /// [`Self::prepare_module_load`], it never type-checks: the extension is the
  /// extension author's code, not the app's. Like an ordinary worker's, its
  /// static imports are checked as dynamic ones, so a `file:` import needs
  /// read access in `permissions` (see `ExtensionRegistry`).
  pub async fn build_extension_graph(
    &self,
    graph: &mut ModuleGraph,
    root: ModuleSpecifier,
    permissions: PermissionsContainer,
  ) -> Result<(), PrepareModuleLoadError> {
    let loader = self
      .module_graph_builder
      .create_graph_loader_with_permissions(permissions, None);
    let roots = vec![root];
    self
      .module_graph_builder
      .build_graph_roots(
        graph,
        roots.clone(),
        BuildGraphOptions {
          is_dynamic: true,
          loader: Some(&loader),
        },
      )
      .await?;
    self.graph_roots_valid(
      graph,
      &roots,
      GraphRootsValidOptions {
        allow_unknown_media_types: false,
        allow_unknown_jsr_exports: false,
        allow_sloppy_imports_hints_for_unreferenced_roots: false,
        // (Ende only.) A dynamic import's error reaches the program.
        allow_folder_hints: false,
      },
    )?;
    // (Ende only.) It doesn't write the lockfile: `ende grants` builds these
    // graphs and must not change ende.lock. Callers that should write call
    // `write_lockfile`.
    Ok(())
  }

  /// (Ende only.) Writes the lockfile if there is one and it changed.
  pub fn write_lockfile(&self) -> Result<(), PrepareModuleLoadError> {
    if let Some(lockfile) = &self.lockfile {
      lockfile.write_if_changed()?;
    }
    Ok(())
  }

  pub async fn reload_specifiers(
    &self,
    graph: &mut ModuleGraph,
    specifiers: Vec<ModuleSpecifier>,
    is_dynamic: bool,
    permissions: PermissionsContainer,
    // (Ende only.) As in `PrepareModuleLoadOptions`, with the entry points.
    project_folder: Option<(ProjectFolder, Vec<ModuleSpecifier>)>,
  ) -> Result<(), PrepareModuleLoadError> {
    log::debug!(
      "Reloading modified files: {}",
      specifiers
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
    );
    let _pb_clear_guard = self.progress_bar.deferred_keep_initialize_alive();

    let mut loader = self
      .module_graph_builder
      .create_graph_loader_with_permissions(permissions, None);
    if let Some((project_folder, entry_points)) = project_folder {
      loader.set_project_folder(project_folder, entry_points);
    }
    self
      .module_graph_builder
      .build_graph(
        graph,
        BuildGraphRequest::Reload(specifiers),
        BuildGraphOptions {
          is_dynamic,
          loader: Some(&loader),
        },
      )
      .await?;

    if let Some(lockfile) = &self.lockfile {
      lockfile.write_if_changed()?;
    }

    Ok(())
  }

  pub fn graph_roots_valid(
    &self,
    graph: &ModuleGraph,
    roots: &[ModuleSpecifier],
    options: GraphRootsValidOptions,
  ) -> Result<(), JsErrorBox> {
    self
      .module_graph_builder
      .graph_roots_valid(graph, roots, options)
  }
}

struct SharedCliModuleLoaderState {
  graph_kind: GraphKind,
  lib_window: TsTypeLib,
  lib_worker: TsTypeLib,
  initial_cwd: PathBuf,
  is_inspecting: bool,
  is_repl: bool,
  /// (Ende only.) `ende lint`, whose only code is its lint plugins (see
  /// `check_lint_plugin_data_import`).
  is_lint: bool,
  code_cache: Option<Arc<CodeCache>>,
  file_fetcher: Arc<CliFileFetcher>,
  main_module_graph_container: Arc<MainModuleGraphContainer>,
  module_load_preparer: Arc<ModuleLoadPreparer>,
  parsed_source_cache: Arc<ParsedSourceCache>,
  module_loader: Arc<CliEndeResolverModuleLoader>,
  resolver: Arc<CliResolver>,
  sys: CliSys,
  in_flight_loads_tracker: InFlightModuleLoadsTracker,
  maybe_eszip_loader: Option<Arc<EszipModuleLoader>>,
  watcher_communicator: Option<Arc<WatcherCommunicator>>,
  extensions: Arc<ExtensionRegistry>,
  /// The app's `isolate` rules, when it declares any.
  sandboxes: Option<Arc<SandboxRegistry>>,
  /// What the lockfile's `isolate` pins hold the app to.
  pin_checks: Option<Arc<crate::isolate::PinChecks>>,
  /// Where the app's imports need no read access (see
  /// `CliOptions::project_folder`).
  project_folder: ProjectFolder,
  /// (Ende only.) With hot module replacement, the files that are in use other
  /// than as a module of the main thread: in workers, or as data.
  used_elsewhere: Option<Mutex<FxHashSet<ModuleSpecifier>>>,
}

struct InFlightModuleLoadsTracker {
  loads_number: Arc<AtomicU16>,
  cleanup_task_timeout: u64,
  cleanup_task_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl InFlightModuleLoadsTracker {
  pub fn increase(&self) {
    self.loads_number.fetch_add(1, Ordering::Relaxed);
    if let Some(task) = self.cleanup_task_handle.lock().take() {
      task.abort();
    }
  }

  pub fn decrease(&self, parsed_source_cache: &Arc<ParsedSourceCache>) {
    let prev = self.loads_number.fetch_sub(1, Ordering::Relaxed);
    if prev == 1 {
      let parsed_source_cache = parsed_source_cache.clone();
      let timeout = self.cleanup_task_timeout;
      let task_handle = tokio::spawn(async move {
        // We use a timeout here, which is defined to 10s,
        // so that in situations when dynamic imports are loaded after the startup,
        // we don't need to recompute and analyze multiple modules.
        tokio::time::sleep(std::time::Duration::from_millis(timeout)).await;
        parsed_source_cache.free_all();
      });
      let maybe_prev_task =
        self.cleanup_task_handle.lock().replace(task_handle);
      if let Some(prev_task) = maybe_prev_task {
        prev_task.abort();
      }
    }
  }
}

pub struct CliModuleLoaderFactory {
  shared: Arc<SharedCliModuleLoaderState>,
}

impl CliModuleLoaderFactory {
  #[allow(clippy::too_many_arguments, reason = "construction")]
  pub fn new(
    options: &CliOptions,
    code_cache: Option<Arc<CodeCache>>,
    file_fetcher: Arc<CliFileFetcher>,
    main_module_graph_container: Arc<MainModuleGraphContainer>,
    module_load_preparer: Arc<ModuleLoadPreparer>,
    parsed_source_cache: Arc<ParsedSourceCache>,
    module_loader: Arc<CliEndeResolverModuleLoader>,
    resolver: Arc<CliResolver>,
    sys: CliSys,
    maybe_eszip_loader: Option<Arc<EszipModuleLoader>>,
    watcher_communicator: Option<Arc<WatcherCommunicator>>,
    extensions: Arc<ExtensionRegistry>,
    sandboxes: Option<Arc<SandboxRegistry>>,
    pin_checks: Option<Arc<crate::isolate::PinChecks>>,
  ) -> Self {
    Self {
      shared: Arc::new(SharedCliModuleLoaderState {
        graph_kind: options.graph_kind(),
        lib_window: options.ts_type_lib_window(),
        lib_worker: options.ts_type_lib_worker(),
        initial_cwd: options.initial_cwd().to_path_buf(),
        is_inspecting: options.is_inspecting(),
        is_repl: matches!(options.sub_command(), EndeSubcommand::Repl(_)),
        is_lint: matches!(options.sub_command(), EndeSubcommand::Lint(_)),
        project_folder: options.project_folder(),
        code_cache,
        file_fetcher,
        main_module_graph_container,
        module_load_preparer,
        parsed_source_cache,
        module_loader,
        resolver,
        sys,
        in_flight_loads_tracker: InFlightModuleLoadsTracker {
          loads_number: Arc::new(AtomicU16::new(0)),
          cleanup_task_timeout: 10_000,
          cleanup_task_handle: Arc::new(Mutex::new(None)),
        },
        maybe_eszip_loader,
        watcher_communicator,
        extensions,
        sandboxes,
        pin_checks,
        used_elsewhere: options.has_hmr().then(Default::default),
      }),
    }
  }

  /// (Ende only.) For hot module replacement in the main thread.
  pub fn hot_graph(&self) -> HotGraph {
    HotGraph::new(self.shared.clone())
  }

  #[allow(clippy::too_many_arguments, reason = "construction")]
  fn create_with_lib<TGraphContainer: ModuleGraphContainer>(
    &self,
    graph_container: TGraphContainer,
    lib: TsTypeLib,
    is_worker: bool,
    parent_permissions: PermissionsContainer,
    permissions: PermissionsContainer,
    maybe_main_module_blob: Option<(ModuleSpecifier, Arc<Blob>)>,
    extension_name: Option<String>,
    sandbox: Option<SandboxId>,
    nests_sandboxes: bool,
  ) -> CreateModuleLoaderResult {
    let module_loader =
      Rc::new(CliModuleLoader(Rc::new(CliModuleLoaderInner {
        lib,
        is_worker,
        extension_name,
        nests_sandboxes,
        sandbox,
        sandbox_entries: Default::default(),
        parent_permissions,
        permissions,
        graph_container,
        shared: self.shared.clone(),
        loaded_files: Default::default(),
        entry_points: Default::default(),
        jsr_derived_inline_modules: Default::default(),
        maybe_main_module_blob,
      })));
    CreateModuleLoaderResult { module_loader }
  }
}

impl ModuleLoaderFactory for CliModuleLoaderFactory {
  fn create_for_main(
    &self,
    root_permissions: PermissionsContainer,
  ) -> CreateModuleLoaderResult {
    self.create_with_lib(
      (*self.shared.main_module_graph_container).clone(),
      self.shared.lib_window,
      /* is worker */ false,
      root_permissions.clone(),
      root_permissions,
      None,
      None,
      None,
      false,
    )
  }

  fn create_for_worker(
    &self,
    parent_permissions: PermissionsContainer,
    permissions: PermissionsContainer,
    maybe_main_module_blob: Option<(ModuleSpecifier, Arc<Blob>)>,
  ) -> CreateModuleLoaderResult {
    // A worker a sandbox starts (its thread carries the sandbox's label, see
    // `spawn_worker`) is part of that sandbox: it may load the sandbox's
    // own modules, as the sandbox does.
    let sandbox = match ende_runtime::ende_permissions::current_thread_label() {
      Some(ende_runtime::ende_permissions::ThreadLabel::Sandbox(rule)) => Some(
        self
          .shared
          .sandboxes
          .as_ref()
          .and_then(|sandboxes| sandboxes.id_of(&rule).ok())
          .unwrap_or(SandboxId(usize::MAX)),
      ),
      _ => None,
    };
    self.create_with_lib(
      // create a fresh module graph for the worker
      WorkerModuleGraphContainer::new(Arc::new(ModuleGraph::new(
        self.shared.graph_kind,
      ))),
      self.shared.lib_worker,
      /* is worker */ true,
      parent_permissions,
      permissions,
      maybe_main_module_blob,
      None,
      sandbox,
      false,
    )
  }

  fn create_for_extension_worker(
    &self,
    loader_permissions: PermissionsContainer,
    permissions: PermissionsContainer,
    extension_name: String,
  ) -> CreateModuleLoaderResult {
    // Start from the graph the extension's manifest was read from, so the
    // worker runs that code rather than fetching the source again.
    let graph = self
      .shared
      .extensions
      .prepared_graph(&extension_name)
      .map(|graph| (*graph).clone())
      .unwrap_or_else(|| ModuleGraph::new(self.shared.graph_kind));
    self.create_with_lib(
      WorkerModuleGraphContainer::new(Arc::new(graph)),
      self.shared.lib_worker,
      /* is worker */ true,
      loader_permissions,
      permissions,
      None,
      Some(extension_name),
      None,
      false,
    )
  }

  fn create_for_sandbox_worker(
    &self,
    permissions: PermissionsContainer,
    rule: String,
  ) -> CreateModuleLoaderResult {
    let sandbox = self
      .shared
      .sandboxes
      .as_ref()
      .and_then(|sandboxes| sandboxes.id_of(&rule).ok());
    // The sandbox's own static code is fetched as the app fetched the rest
    // of its graph (for a nested sandbox too: the app's graph holds it);
    // everything else it loads, with its own permissions.
    let loader_permissions =
      permissions.top_app().unwrap_or_else(|| permissions.clone());
    self.create_with_lib(
      // Starts empty: entries add the sandbox's static graph as they load.
      WorkerModuleGraphContainer::new(Arc::new(ModuleGraph::new(
        self.shared.graph_kind,
      ))),
      self.shared.lib_worker,
      /* is worker */ true,
      loader_permissions,
      permissions,
      None,
      None,
      // A loader for a rule that doesn't exist serves nothing: every
      // module then looks outside its sandbox.
      Some(sandbox.unwrap_or(SandboxId(usize::MAX))),
      true,
    )
  }
}

struct ModuleCodeStringSource {
  pub code: ModuleSourceCode,
  pub found_url: ModuleSpecifier,
  pub module_type: ModuleType,
}

struct CliModuleLoaderInner<TGraphContainer: ModuleGraphContainer> {
  lib: TsTypeLib,
  is_worker: bool,
  /// For an extension's worker, the extension's name. Its static graph is
  /// fetched with `parent_permissions` (imports only); see
  /// `ExtensionRegistry`.
  extension_name: Option<String>,
  /// For a sandbox's worker (`isolate` in ende.json), its rule. Its graph
  /// holds only the sandbox's static code (see `prepare_load`).
  sandbox: Option<SandboxId>,
  /// The entries the app loaded in this sandbox so far.
  sandbox_entries: RefCell<Vec<ModuleSpecifier>>,
  /// For a sandbox's own worker (not one it starts): it may import other
  /// rules' packages, each through a proxy to a sandbox nested in it.
  nests_sandboxes: bool,
  /// The initial set of permissions used to resolve the static imports in the
  /// worker. These are "allow all" for main worker, and parent thread
  /// permissions for Web Worker.
  parent_permissions: PermissionsContainer,
  permissions: PermissionsContainer,
  shared: Arc<SharedCliModuleLoaderState>,
  graph_container: TGraphContainer,
  loaded_files: RefCell<FxHashSet<ModuleSpecifier>>,
  /// (Ende only.) The main thread's modules named on the command line (the
  /// main module, preloads, a test's file), which may be outside the project
  /// folder. Their imports may not.
  entry_points: RefCell<FxHashSet<ModuleSpecifier>>,
  jsr_derived_inline_modules: RefCell<FxHashSet<ModuleSpecifier>>,
  /// For blob/object-URL module workers, the captured root blob and its
  /// specifier. Captured synchronously at worker construction so that a
  /// subsequent `URL.revokeObjectURL` cannot race the worker's module load.
  /// Its content and media type are injected into the graph during
  /// `prepare_load`.
  maybe_main_module_blob: Option<(ModuleSpecifier, Arc<Blob>)>,
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
#[error("Unable to get CWD")]
#[class(inherit)]
pub struct UnableToGetCwdError(#[source] pub std::io::Error);

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum ResolveReferrerError {
  #[class(inherit)]
  #[error(transparent)]
  UnableToGetCwd(#[from] UnableToGetCwdError),
  #[class(inherit)]
  #[error(transparent)]
  PathToUrl(#[from] PathToUrlError),
  #[class(inherit)]
  #[error(transparent)]
  ModuleResolution(#[from] ModuleResolutionError),
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum CliModuleLoaderError {
  #[class(inherit)]
  #[error(transparent)]
  Fetch(#[from] ende_resolver::file_fetcher::FetchError),
  #[class(inherit)]
  #[error(transparent)]
  LoadCodeSource(#[from] LoadCodeSourceError),
  #[class(inherit)]
  #[error(transparent)]
  LoadPreparedModule(#[from] LoadPreparedModuleError),
  #[class(inherit)]
  #[error(transparent)]
  PathToUrl(#[from] PathToUrlError),
  #[class(inherit)]
  #[error(transparent)]
  ResolveReferrer(#[from] ResolveReferrerError),
}

/// Applies `ende_resolver::patch_react_cves` to JavaScript module source,
/// handling both string and (valid UTF-8) byte representations without
/// allocating when no patch is needed.
fn patch_react_cves_source(
  specifier: &ModuleSpecifier,
  code: ModuleSourceCode,
) -> ModuleSourceCode {
  // Borrow the source as `&str` and compute the patched output (if any) in an
  // inner scope so the borrow of `code` ends before we move it below.
  let patched: Option<String> = {
    let src = match &code {
      ModuleSourceCode::String(s) => s.as_str(),
      ModuleSourceCode::Bytes(b) => match std::str::from_utf8(b.as_bytes()) {
        Ok(s) => s,
        // Non UTF-8 source can't contain the ASCII patterns we look for.
        Err(_) => return code,
      },
    };
    match ende_resolver::patch_react_cves(
      specifier.as_str(),
      Cow::Borrowed(src),
    ) {
      Cow::Borrowed(_) => None,
      Cow::Owned(s) => Some(s),
    }
  };
  match patched {
    Some(s) => ModuleSourceCode::String(s.into()),
    None => code,
  }
}

/// (Ende only.) How a local import of `requested_module_type` is worded in
/// a denial: "is imported as text".
fn import_how(requested_module_type: &RequestedModuleType) -> String {
  match requested_module_type {
    RequestedModuleType::None => "is imported".to_string(),
    RequestedModuleType::Json => "is imported as JSON".to_string(),
    RequestedModuleType::Text => "is imported as text".to_string(),
    RequestedModuleType::Bytes => "is imported as bytes".to_string(),
    RequestedModuleType::Other(kind) => format!("is imported as {kind}"),
  }
}

fn has_prepared_dynamic_import(
  graph: &ModuleGraph,
  specifier: &ModuleSpecifier,
  maybe_referrer: Option<&str>,
) -> bool {
  let Some(referrer) =
    maybe_referrer.and_then(|referrer| ModuleSpecifier::parse(referrer).ok())
  else {
    return false;
  };
  let Some(referrer) = graph.get(&referrer) else {
    return false;
  };
  let specifier = graph.resolve(specifier);
  referrer.dependencies().values().any(|dependency| {
    dependency.is_dynamic
      && dependency
        .get_code()
        .is_some_and(|dependency| graph.resolve(dependency) == specifier)
  })
}

impl<TGraphContainer: ModuleGraphContainer>
  CliModuleLoaderInner<TGraphContainer>
{
  async fn load_inner(
    &self,
    specifier: &ModuleSpecifier,
    maybe_referrer: Option<&ModuleSpecifier>,
    requested_module_type: &RequestedModuleType,
  ) -> Result<ModuleSource, ModuleLoaderError> {
    if specifier.path().ends_with(".node") {
      return Err(JsErrorBox::type_error(format!(
        "\"{specifier}\" — native Node.js addons are not supported in Ende."
      )));
    }

    let code_source = self
      .load_code_source(specifier, maybe_referrer, requested_module_type)
      .await
      .map_err(JsErrorBox::from_err)?;

    self.code_source_to_module_source(specifier, code_source)
  }

  fn try_load_inner_sync(
    &self,
    specifier: &ModuleSpecifier,
    requested_module_type: &RequestedModuleType,
  ) -> Option<Result<ModuleSource, ModuleLoaderError>> {
    if specifier.path().ends_with(".node") {
      return None;
    }

    let code_source = match self
      .try_load_code_source_sync(specifier, requested_module_type)
      .map_err(JsErrorBox::from_err)
    {
      Ok(Some(code_source)) => code_source,
      Ok(None) => return None,
      Err(err) => return Some(Err(err)),
    };

    Some(self.code_source_to_module_source(specifier, code_source))
  }

  fn code_source_to_module_source(
    &self,
    specifier: &ModuleSpecifier,
    code_source: ModuleCodeStringSource,
  ) -> Result<ModuleSource, ModuleLoaderError> {
    let code = if self.shared.is_inspecting
      || code_source.module_type == ModuleType::Wasm
    {
      // we need the code with the source map in order for
      // it to work with --inspect or --inspect-brk
      code_source.code
    } else {
      // v8 is slower when source maps are present, so we strip them
      code_without_source_map(code_source.code)
    };

    // Apply load-time security mitigations for known React Server Components
    // CVEs to JavaScript source. Opt in via `ENDE_PATCH_REACT_CVE`. See
    // `ende_resolver::patch_react_cves`.
    let code = if code_source.module_type == ModuleType::JavaScript
      && ende_resolver::is_react_cve_patch_enabled(&self.shared.sys)
    {
      patch_react_cves_source(specifier, code)
    } else {
      code
    };

    let code_cache = if code_source.module_type == ModuleType::JavaScript {
      self.shared.code_cache.as_ref().map(|cache| {
        let code_hash = FastInsecureHasher::new_ende_versioned()
          .write_hashable(&code)
          .finish();
        let data = cache
          .get_sync(specifier, code_cache::CodeCacheType::EsModule, code_hash)
          .map(Cow::from)
          .inspect(|_| {
            // This log line is also used by tests.
            log::debug!(
              "V8 code cache hit for ES module: {specifier}, [{code_hash:?}]"
            );
          });
        SourceCodeCacheInfo {
          hash: code_hash,
          data,
        }
      })
    } else {
      None
    };

    Ok(ModuleSource::new_with_redirect(
      code_source.module_type,
      code,
      specifier,
      &code_source.found_url,
      code_cache,
    ))
  }

  fn try_load_code_source_sync(
    &self,
    specifier: &ModuleSpecifier,
    requested_module_type: &RequestedModuleType,
  ) -> Result<Option<ModuleCodeStringSource>, CliModuleLoaderError> {
    let graph = self.graph_container.graph();
    let ende_resolver_requested_module_type =
      as_ende_resolver_requested_module_type(requested_module_type);
    let Some(prepared_module) =
      self.shared.module_loader.try_load_prepared_module_sync(
        &graph,
        specifier,
        &ende_resolver_requested_module_type,
      )?
    else {
      return Ok(None);
    };

    Ok(Some(self.loaded_module_to_module_code_string_source(
      prepared_module,
      requested_module_type,
    )))
  }

  async fn load_code_source(
    &self,
    specifier: &ModuleSpecifier,
    maybe_referrer: Option<&ModuleSpecifier>,
    requested_module_type: &RequestedModuleType,
  ) -> Result<ModuleCodeStringSource, CliModuleLoaderError> {
    let graph = self.graph_container.graph();
    let ende_resolver_requested_module_type =
      as_ende_resolver_requested_module_type(requested_module_type);
    match self
      .shared
      .module_loader
      .load(
        &graph,
        specifier,
        maybe_referrer,
        &ende_resolver_requested_module_type,
      )
      .await?
    {
      LoadedModuleOrAsset::Module(prepared_module) => {
        Ok(self.loaded_module_to_module_code_string_source(
          prepared_module,
          requested_module_type,
        ))
      }
      LoadedModuleOrAsset::ExternalAsset {
        specifier,
        statically_analyzable,
      } => {
        Ok(
          self
            .load_asset(
              &specifier,
              if statically_analyzable {
                CheckSpecifierKind::Static
              } else {
                // force permissions
                CheckSpecifierKind::Dynamic
              },
              requested_module_type,
            )
            .await?,
        )
      }
    }
  }

  fn loaded_module_to_module_code_string_source(
    &self,
    loaded_module: LoadedModule,
    requested_module_type: &RequestedModuleType,
  ) -> ModuleCodeStringSource {
    ModuleCodeStringSource {
      code: loaded_module_source_to_module_source_code(loaded_module.source),
      found_url: loaded_module.specifier.into_owned(),
      module_type: module_type_from_media_and_requested_type(
        loaded_module.media_type,
        requested_module_type,
      ),
    }
  }

  async fn load_asset(
    &self,
    specifier: &ModuleSpecifier,
    check_specifier_kind: CheckSpecifierKind,
    requested_module_type: &RequestedModuleType,
  ) -> Result<ModuleCodeStringSource, ende_resolver::file_fetcher::FetchError>
  {
    // An extension's static text or bytes imports are held to its loader
    // permissions as dynamic ones are, like the rest of its static graph:
    // only files in its own directory (see `ExtensionRegistry`).
    let (permissions, check_specifier_kind) = if self.extension_name.is_some()
      && check_specifier_kind == CheckSpecifierKind::Static
    {
      (&self.parent_permissions, CheckSpecifierKind::Dynamic)
    } else if self.sandbox.is_some()
      && check_specifier_kind == CheckSpecifierKind::Static
    {
      // A sandbox's static text or bytes import: its own files are part of
      // its code, fetched as the app fetched it; anything else is data it
      // reads, which needs its own read permission.
      if self.in_own_sandbox(specifier) {
        (&self.parent_permissions, CheckSpecifierKind::Static)
      } else {
        (&self.permissions, CheckSpecifierKind::Dynamic)
      }
    } else {
      (&self.permissions, check_specifier_kind)
    };
    // (Ende only.) Checked again where the read finds the file (see
    // `check_outside_import`, which checks it by its path first).
    let how = import_how(requested_module_type);
    let project_boundary = self.needs_project_boundary(specifier).then(|| {
      ende_resolver::file_fetcher::ProjectBoundary {
        folder: &self.shared.project_folder,
        how: &how,
      }
    });
    let file = self
      .shared
      .file_fetcher
      .fetch_with_options(
        specifier,
        // Always check against this worker's own permissions, never the
        // broader `parent_permissions`. Dynamic `import()` of a text/bytes
        // asset (`with { type: "text" | "bytes" }`) returns the file's raw
        // contents to the caller and therefore requires read access; routing
        // it through `parent_permissions` would let a worker created with
        // restricted permissions read files its parent can but it cannot.
        // For statically analyzable imports `check_specifier` skips the read
        // grant (only rules naming the path apply), and `check_data_import`
        // has already checked one from outside the project folder.
        FetchPermissionsOptionRef::Restricted(
          permissions,
          check_specifier_kind,
        ),
        FetchOptions {
          local: FetchLocalOptions {
            include_mtime: false,
          },
          maybe_auth: None,
          maybe_accept: None,
          maybe_cache_setting: Some(
            &ende_cache_dir::file_fetcher::CacheSetting::Use,
          ),
          project_boundary,
        },
      )
      .await?;

    let module_type = match requested_module_type {
      RequestedModuleType::Text => ModuleType::Text,
      RequestedModuleType::Bytes => ModuleType::Bytes,
      RequestedModuleType::Other(kind) => ModuleType::Other(kind.clone()),
      RequestedModuleType::None => {
        match file.resolve_media_type_and_charset().0 {
          MediaType::Wasm => ModuleType::Wasm,
          _ => ModuleType::JavaScript,
        }
      }
      t => unreachable!("{t}"),
    };

    Ok(ModuleCodeStringSource {
      code: ModuleSourceCode::Bytes(file.source.into()),
      found_url: file.url,
      module_type,
    })
  }

  async fn maybe_reload_dynamic(
    &self,
    graph: &ModuleGraph,
    specifier: &ModuleSpecifier,
    permissions: &PermissionsContainer,
  ) -> Result<bool, PrepareModuleLoadError> {
    let specifiers_to_reload =
      self.check_specifiers_to_reload_for_dynamic_import(graph, specifier);

    if specifiers_to_reload.is_empty() {
      return Ok(false);
    }

    let mut graph_permit = self.graph_container.acquire_update_permit().await;
    let graph = graph_permit.graph_mut();
    self
      .shared
      .module_load_preparer
      .reload_specifiers(
        graph,
        specifiers_to_reload,
        /* is dynamic */ true,
        permissions.clone(),
        None,
      )
      .await?;
    graph_permit.commit();
    Ok(true)
  }

  fn check_specifiers_to_reload_for_dynamic_import(
    &self,
    graph: &ModuleGraph,
    specifier: &ModuleSpecifier,
  ) -> Vec<ModuleSpecifier> {
    let mut specifiers_to_reload = Vec::new();
    let mut module_iter = graph.walk(
      std::iter::once(specifier),
      WalkOptions {
        check_js: deno_graph::CheckJsOption::False,
        follow_dynamic: false,
        kind: GraphKind::CodeOnly,
        prefer_fast_check_graph: false,
      },
    );
    while let Some((specifier, module_entry)) = module_iter.next() {
      if specifier.scheme() != "file"
        || self.loaded_files.borrow().contains(specifier)
      {
        module_iter.skip_previous_dependencies(); // no need to analyze this module's dependencies
        continue;
      }
      let should_reload = match module_entry {
        deno_graph::ModuleEntryRef::Module(module) => {
          self.has_module_changed_on_file_system(specifier, module.mtime())
        }
        deno_graph::ModuleEntryRef::Err(err) => {
          if matches!(
            err.as_kind(),
            deno_graph::ModuleErrorKind::Missing { .. }
          ) {
            self.mtime_of_specifier(specifier).is_some() // it exists now
          } else {
            self.has_module_changed_on_file_system(specifier, err.mtime())
          }
        }
        deno_graph::ModuleEntryRef::Redirect(_) => false,
      };
      if should_reload {
        specifiers_to_reload.push(specifier.clone());
      }
    }

    self.loaded_files.borrow_mut().insert(specifier.clone());

    specifiers_to_reload
  }

  fn has_module_changed_on_file_system(
    &self,
    specifier: &ModuleSpecifier,
    mtime: Option<SystemTime>,
  ) -> bool {
    let Some(loaded_mtime) = mtime else {
      return false;
    };
    self
      .mtime_of_specifier(specifier)
      .map(|mtime| mtime > loaded_mtime)
      .unwrap_or(false)
  }

  fn mtime_of_specifier(
    &self,
    specifier: &ModuleSpecifier,
  ) -> Option<SystemTime> {
    deno_path_util::url_to_file_path(specifier)
      .ok()
      .and_then(|path| self.shared.sys.fs_symlink_metadata(&path).ok())
      .and_then(|metadata| metadata.modified().ok())
  }

  #[allow(clippy::result_large_err, reason = "TODO: investigate")]
  fn resolve_referrer(
    &self,
    referrer: &str,
  ) -> Result<ModuleSpecifier, ResolveReferrerError> {
    let referrer = if referrer.is_empty() && self.shared.is_repl {
      // FIXME(bartlomieju): this is a hacky way to provide compatibility with REPL
      // and `Ende.core.evalContext` API. Ideally we should always have a referrer filled
      "./$ende$repl.mts"
    } else {
      referrer
    };

    Ok(if deno_path_util::specifier_has_uri_scheme(referrer) {
      ende_core::resolve_url(referrer)?
    } else if referrer == "." {
      // main module, use the initial cwd
      deno_path_util::resolve_path(referrer, &self.shared.initial_cwd)?
    } else {
      // this cwd check is slow, so try to avoid it
      #[allow(
        clippy::disallowed_methods,
        reason = "ok, actually needs the current cwd"
      )]
      let cwd = std::env::current_dir().map_err(UnableToGetCwdError)?;
      deno_path_util::resolve_path(referrer, &cwd)?
    })
  }

  fn inner_resolve(
    &self,
    raw_specifier: &str,
    raw_referrer: &str,
    kind: ende_core::ResolutionKind,
    is_import_meta: bool,
  ) -> Result<ModuleSpecifier, ModuleLoaderError> {
    fn ensure_not_jsr_non_jsr_remote_import(
      specifier: &ModuleSpecifier,
      is_jsr_referrer: bool,
    ) -> Result<(), JsErrorBox> {
      if is_jsr_referrer
        && !specifier.as_str().starts_with(jsr_url().as_str())
        && matches!(specifier.scheme(), "http" | "https")
      {
        return Err(JsErrorBox::generic(format!(
          "Importing {} blocked. JSR packages cannot import non-JSR remote modules for security reasons.",
          specifier
        )));
      }
      Ok(())
    }

    // `ende eval` and piped stdin have no file on disk — their source is held
    // in memory under a synthetic `$ende$` specifier that is already fully
    // resolved, so the import map has nothing to contribute.
    if matches!(kind, ende_core::ResolutionKind::MainModule)
      && let Ok(url) = ModuleSpecifier::parse(raw_specifier)
      && is_synthetic_module(&url)
    {
      return Ok(url);
    }

    let referrer = self
      .resolve_referrer(raw_referrer)
      .map_err(JsErrorBox::from_err)?;
    let graph = self.graph_container.graph();
    let result = self.shared.resolver.resolve_with_graph(
      graph.as_ref(),
      raw_specifier,
      &referrer,
      deno_graph::Position::zeroed(),
      ende_resolver::workspace::ResolutionKind::Execution,
    );
    let specifier = match result {
      Ok(specifier) => specifier,
      Err(err) => {
        if let Some(specifier) =
          err.maybe_specifier().filter(|_| is_import_meta)
        {
          specifier.clone()
        } else {
          match err.into_kind() {
            ResolveWithGraphErrorKind::Resolution(err) => {
              // todo(dsherret): why do we have a newline here? Document it.
              return Err(JsErrorBox::type_error(format!(
                "{}\n",
                err.to_string_with_range()
              )));
            }
            err => return Err(JsErrorBox::from_err(err)),
          }
        }
      }
    };

    // A type-checked graph redirects `extension:@scope/name` to its type
    // stub; running always loads the proxy.
    let specifier =
      crate::extensions::runtime_specifier(&specifier).unwrap_or(specifier);
    // So does an import of a sandboxed module (see `crate::isolate::types`):
    // running resolves to the module itself, and from there to its proxy.
    let specifier =
      crate::isolate::types::stub_entry(&specifier).unwrap_or(specifier);
    if specifier.scheme() == EXTENSION_SCHEME {
      self.check_extension_import(raw_specifier, &specifier)?;
    }

    // only verify this for an import and not import.meta.resolve
    if !is_import_meta {
      let is_jsr_referrer = referrer.as_str().starts_with(jsr_url().as_str())
        || self.jsr_derived_inline_modules.borrow().contains(&referrer);
      ensure_not_jsr_non_jsr_remote_import(&specifier, is_jsr_referrer)?;
      if is_jsr_referrer && matches!(specifier.scheme(), "data" | "blob") {
        self
          .jsr_derived_inline_modules
          .borrow_mut()
          .insert(specifier.clone());
      }
    }

    if let Some(sandboxes) = &self.shared.sandboxes
      && !is_import_meta
    {
      return self.resolve_sandboxed(
        sandboxes,
        raw_specifier,
        raw_referrer,
        &referrer,
        specifier,
        kind,
        &graph,
      );
    }

    Ok(specifier)
  }
}

impl<TGraphContainer: ModuleGraphContainer>
  CliModuleLoaderInner<TGraphContainer>
{
  /// An `extension:@scope/name` import is allowed only as written, only in
  /// the main thread, and only for a declared extension.
  fn check_extension_import(
    &self,
    raw_specifier: &str,
    specifier: &ModuleSpecifier,
  ) -> Result<(), JsErrorBox> {
    if !raw_specifier.starts_with("extension:") {
      return Err(JsErrorBox::type_error(format!(
        "Import map entries can't point at extensions: \"{raw_specifier}\" resolves to \"{specifier}\". Import \"{specifier}\" directly."
      )));
    }
    if self.extension_name.is_some() {
      return Err(JsErrorBox::type_error(format!(
        "Extensions can't import other extensions: \"{specifier}\" is imported from inside an extension"
      )));
    }
    if self.is_worker {
      return Err(JsErrorBox::type_error(format!(
        "Extensions can only be imported in the main thread, not in a worker: \"{specifier}\""
      )));
    }
    self.shared.extensions.declared(specifier.path())?;
    Ok(())
  }

  /// Where an import resolves to when the app declares `isolate` rules:
  ///
  /// - from outside a sandbox into a module it holds, to the proxy module
  ///   (`isolate:`, see `crate::isolate`), but only in the main thread or a
  ///   sandbox's own worker (a nested rule: the package runs in a sandbox
  ///   nested in that one), and never as a module that runs on its own (a
  ///   main, test or preload module);
  /// - inside a sandbox, to the module itself when it is the sandbox's own
  ///   or outside every sandbox.
  ///
  /// A JSON module in a sandbox is data, so the app imports it as is.
  #[allow(clippy::too_many_arguments, reason = "resolution context")]
  fn resolve_sandboxed(
    &self,
    sandboxes: &SandboxRegistry,
    raw_specifier: &str,
    raw_referrer: &str,
    referrer: &ModuleSpecifier,
    specifier: ModuleSpecifier,
    kind: ende_core::ResolutionKind,
    graph: &ModuleGraph,
  ) -> Result<ModuleSpecifier, JsErrorBox> {
    if specifier.scheme() == crate::isolate::ENTRY_SCHEME {
      // Only a sandbox's harness loads its entries this way.
      if self.sandbox.is_none() {
        return Err(JsErrorBox::type_error(format!(
          "\"{specifier}\" can only be imported inside a sandbox"
        )));
      }
      return Ok(specifier);
    }
    if specifier.scheme() == ISOLATE_SCHEME {
      if self.is_worker && !self.nests_sandboxes {
        return Err(JsErrorBox::type_error(format!(
          "\"{specifier}\" can only be imported in the app's main thread or a sandbox's own worker"
        )));
      }
      return Ok(specifier);
    }
    // A module two rules claim, neither inside the other, runs nowhere:
    // the same refusal wherever it is imported or started from.
    if let Some(error) = sandboxes.ambiguity_error(graph, &specifier) {
      return Err(error);
    }
    let id = match (self.sandbox, sandboxes.sandbox_of(graph, &specifier)) {
      (_, None) => return Ok(specifier),
      (Some(own), Some(id)) if id == own => return Ok(specifier),
      (_, Some(id)) => id,
    };
    let rule = sandboxes.matcher(id);
    if let Some(own) = self.sandbox
      && !self.nests_sandboxes
    {
      return Err(sandboxes.nested_in_worker_error(
        own,
        id,
        &specifier,
        raw_referrer,
      ));
    }
    if self.is_worker && !self.nests_sandboxes {
      return Err(JsErrorBox::type_error(format!(
        "\"{specifier}\" is in the sandbox of isolate[\"{rule}\"], and sandboxed packages can only be imported in the main thread, not in a worker"
      )));
    }
    if matches!(kind, ende_core::ResolutionKind::MainModule)
      || raw_referrer == "."
    {
      return Err(JsErrorBox::type_error(format!(
        "\"{specifier}\" is in the sandbox of isolate[\"{rule}\"], so it can't run on its own: a sandboxed package runs only when the app imports it. Exclude it from the files to run"
      )));
    }
    if let Some(deno_graph::Module::Json(_)) =
      graph.get(graph.resolve(&specifier))
    {
      return Ok(specifier);
    }
    let requested = if matches!(kind, ende_core::ResolutionKind::DynamicImport)
    {
      Requested {
        names: Default::default(),
        all: true,
      }
    } else {
      sandboxes.requested_by(
        referrer,
        raw_specifier,
        self.code_that_runs(referrer),
      )
    };
    Ok(crate::isolate::proxy_specifier(&specifier, &requested))
  }

  /// The JavaScript V8 runs for the app's module `specifier`.
  fn code_that_runs(&self, specifier: &ModuleSpecifier) -> Option<String> {
    let source = self
      .try_load_code_source_sync(specifier, &RequestedModuleType::None)
      .ok()??;
    match source.code {
      ModuleSourceCode::String(code) => Some(code.as_str().to_string()),
      ModuleSourceCode::Bytes(bytes) => {
        String::from_utf8(bytes.as_bytes().to_vec()).ok()
      }
    }
  }

  /// The proxy module of an `isolate:` specifier (see `crate::isolate`).
  fn load_sandbox_proxy(
    &self,
    specifier: &ModuleSpecifier,
    requested_module_type: &RequestedModuleType,
  ) -> Result<ModuleSource, ModuleLoaderError> {
    let Some(sandboxes) = &self.shared.sandboxes else {
      return Err(JsErrorBox::type_error(format!(
        "\"{specifier}\": ende.json has no isolate rules"
      )));
    };
    if self.is_worker && !self.nests_sandboxes {
      return Err(JsErrorBox::type_error(format!(
        "\"{specifier}\" can only be imported in the app's main thread or a sandbox's own worker"
      )));
    }
    let (entry, requested) = crate::isolate::parse_proxy_specifier(specifier)?;
    if !matches!(requested_module_type, RequestedModuleType::None) {
      return Err(JsErrorBox::type_error(format!(
        "\"{entry}\" is in a sandbox, so it can only be imported as a module, not as text, bytes or JSON"
      )));
    }
    let graph = self.graph_container.graph();
    let code = sandboxes.proxy_module(&graph, &entry, &requested)?;
    Ok(ModuleSource::new(
      ModuleType::JavaScript,
      ModuleSourceCode::String(code.into()),
      specifier,
      None,
    ))
  }

  /// Errors unless the app's loader may load `specifier` itself: a module a
  /// sandbox holds runs only in its worker, behind a proxy (`resolve`
  /// guarantees that; this is a second line). Data the app reads (JSON,
  /// text, bytes) isn't code, so it may. A sandbox's loader may load only
  /// its own modules and those outside every sandbox, and the data it
  /// reads from outside its own sandbox needs its read permission.
  fn check_sandboxed_load(
    &self,
    specifier: &ModuleSpecifier,
    requested_module_type: &RequestedModuleType,
  ) -> Result<(), JsErrorBox> {
    let Some(sandboxes) = &self.shared.sandboxes else {
      return Ok(());
    };
    if specifier.scheme() == ISOLATE_SCHEME
      || specifier.scheme() == crate::isolate::ENTRY_SCHEME
      || matches!(
        requested_module_type,
        RequestedModuleType::Text | RequestedModuleType::Bytes
      )
    {
      return Ok(());
    }
    let main_graph = self.shared.main_module_graph_container.graph();
    let graph = self.graph_container.graph();
    let is_json =
      matches!(
        graph.get(graph.resolve(specifier)),
        Some(deno_graph::Module::Json(_))
      ) || matches!(requested_module_type, RequestedModuleType::Json);
    if let Some(error) = sandboxes.ambiguity_error(&graph, specifier) {
      return Err(error);
    }
    let target = sandboxes
      .sandbox_of(&graph, specifier)
      .or_else(|| sandboxes.sandbox_of(&main_graph, specifier));
    match (self.sandbox, target) {
      (None, Some(id)) if !is_json => Err(JsErrorBox::type_error(format!(
        "\"{specifier}\" is in the sandbox of isolate[\"{}\"], so it runs only there, imported from outside through its proxy",
        sandboxes.matcher(id)
      ))),
      // Another rule's package runs only in its own sandbox, nested in this
      // one, behind its proxy.
      (Some(own), Some(inner)) if own != inner => {
        Err(sandboxes.nested_load_error(own, inner, specifier))
      }
      // A local file outside the sandbox's own folder (by where it really
      // is), code or data, is read with the sandbox's own read access.
      // Remote modules in the app's graph are pinned code that carries no
      // capability, so they load.
      (Some(_), _)
        if specifier.scheme() == "file" && !self.in_own_sandbox(specifier) =>
      {
        self
          .permissions
          .check_specifier(specifier, CheckSpecifierKind::Dynamic)
          .map_err(JsErrorBox::from_err)
      }
      _ => Ok(()),
    }
  }

  /// (Ende only.) Lint plugins have no read access, and importing a local
  /// file as data (text, bytes, JSON, CSS) reads it, static or dynamic, even
  /// from inside the project folder, where a checkout's `.git/config` can
  /// hold a token. Their own code still loads, as does anything remote.
  fn check_lint_plugin_data_import(
    &self,
    specifier: &ModuleSpecifier,
    requested_module_type: &RequestedModuleType,
  ) -> Result<(), JsErrorBox> {
    if !self.shared.is_lint || specifier.scheme() != "file" {
      return Ok(());
    }
    let how = match requested_module_type {
      RequestedModuleType::None => return Ok(()),
      RequestedModuleType::Json => "JSON".to_string(),
      RequestedModuleType::Text => "text".to_string(),
      RequestedModuleType::Bytes => "bytes".to_string(),
      RequestedModuleType::Other(kind) => kind.to_string(),
    };
    let path = deno_path_util::url_to_file_path(specifier)
      .map(|path| path.display().to_string())
      .unwrap_or_else(|_| specifier.to_string());
    Err(JsErrorBox::new(
      "NotCapable",
      format!(
        "Lint plugins can't import local files as data: \"{path}\" is \
         imported as {how}. Lint plugins have no read access; they get the \
         file's text and AST from the linter."
      ),
    ))
  }

  /// (Ende only.) A local import from outside the project folder (by where
  /// the file really is), code or data, static or dynamic, needs read
  /// access: data hands the program the file's contents, and code its
  /// exports. Entry points named on the command line don't. The graph
  /// loader checks the same as it fetches code (`set_project_folder`); this
  /// covers what it doesn't fetch (text and bytes) or fetched earlier (a
  /// graph `ende test` built to type-check). Extensions and sandboxes keep
  /// their own rules (`load_asset`, `check_sandboxed_load`).
  fn check_outside_import(
    &self,
    specifier: &ModuleSpecifier,
    requested_module_type: &RequestedModuleType,
  ) -> Result<(), PermissionCheckError> {
    if !self.needs_project_boundary(specifier) {
      return Ok(());
    }
    let Ok(path) = deno_path_util::url_to_file_path(specifier) else {
      return Ok(());
    };
    let project_folder = &self.shared.project_folder;
    // A missing file (or one only in memory) reveals nothing.
    if !self.shared.sys.fs_is_file_no_err(&path)
      || project_folder.contains(&path)
    {
      return Ok(());
    }
    self
      .permissions
      .check_import_outside_project(specifier, || {
        project_folder
          .outside_message(&path, &import_how(requested_module_type))
      })
  }

  /// (Ende only.) Whether `specifier`, imported here, needs read access
  /// when outside the project folder (see `check_outside_import`).
  fn needs_project_boundary(&self, specifier: &ModuleSpecifier) -> bool {
    specifier.scheme() == "file"
      && self.extension_name.is_none()
      && self.sandbox.is_none()
      && !self.entry_points.borrow().contains(specifier)
  }

  /// (Ende only.) Reads `specifier` for the error printer, a file no module
  /// of the graph holds the code of: an external source map, or a file a map
  /// names, whose line an error would show. A local file only if the
  /// program could read it itself: with read access, or, for the app's own
  /// code, from inside the project folder, which it may import without any
  /// (see `fetch_local_for_source_map`: judged and read where the file
  /// really is, never prompting). Otherwise a map could show a line of any
  /// file on stderr. Anything else only if the graph holds it (a map is
  /// loaded with the module naming it, under its import checks): the HTTP
  /// cache is shared, and may hold what other programs fetched.
  fn read_for_source_map(
    &self,
    specifier: &ModuleSpecifier,
  ) -> Option<ende_cache_dir::file_fetcher::File> {
    if specifier.scheme() != "file" {
      self.graph_container.graph().get(specifier)?;
      return self
        .shared
        .file_fetcher
        .get_cached_source_or_local(specifier)
        .ok()
        .flatten();
    }
    let app_code = self.extension_name.is_none()
      && self.sandbox.is_none()
      && !self.shared.is_lint;
    self.shared.file_fetcher.fetch_local_for_source_map(
      specifier,
      &self.permissions,
      app_code.then_some(&self.shared.project_folder),
    )
  }

  /// For a sandbox's worker, whether `specifier` is one of its sandbox's
  /// modules, as the app's graph holds them.
  fn in_own_sandbox(&self, specifier: &ModuleSpecifier) -> bool {
    let (Some(own), Some(sandboxes)) = (self.sandbox, &self.shared.sandboxes)
    else {
      return false;
    };
    let main_graph = self.shared.main_module_graph_container.graph();
    sandboxes.is_own(own, &main_graph, specifier)
  }

  /// The proxy module of `extension:@scope/name` (see `ExtensionRegistry`).
  async fn load_extension(
    &self,
    specifier: &ModuleSpecifier,
  ) -> Result<ModuleSource, ModuleLoaderError> {
    let code = self
      .shared
      .extensions
      .proxy_module(specifier.path())
      .await?;
    Ok(ModuleSource::new(
      ModuleType::JavaScript,
      ModuleSourceCode::String(code.into()),
      specifier,
      None,
    ))
  }
}

/// Whether the specifier is an in-memory module with a synthetic `$ende$`
/// file name (e.g. `ende eval` or piped stdin).
fn is_synthetic_module(specifier: &ModuleSpecifier) -> bool {
  if specifier.scheme() != "file" {
    return false;
  }
  let path = specifier.path();
  let file_name = match path.rfind('/') {
    Some(index) => &path[index + 1..],
    None => path,
  };
  file_name.starts_with("$ende$")
}

#[derive(Clone)]
// todo(dsherret): this double Rc boxing is not ideal
pub struct CliModuleLoader<TGraphContainer: ModuleGraphContainer>(
  Rc<CliModuleLoaderInner<TGraphContainer>>,
);

impl<TGraphContainer: ModuleGraphContainer> ModuleLoader
  for CliModuleLoader<TGraphContainer>
{
  fn resolve(
    &self,
    specifier: &str,
    referrer: &str,
    kind: ende_core::ResolutionKind,
  ) -> ende_core::ModuleResolveResponse {
    self.0.inner_resolve(specifier, referrer, kind, false)
  }

  fn import_meta_resolve(
    &self,
    specifier: &str,
    referrer: &str,
  ) -> Result<ModuleSpecifier, ModuleLoaderError> {
    self.0.inner_resolve(
      specifier,
      referrer,
      ende_core::ResolutionKind::DynamicImport,
      true,
    )
  }

  fn load(
    &self,
    specifier: &ModuleSpecifier,
    maybe_referrer: Option<&ModuleLoadReferrer>,
    options: ModuleLoadOptions,
  ) -> ende_core::ModuleLoadResponse {
    let inner = self.0.clone();

    if let Some(eszip_loader) = &inner.shared.maybe_eszip_loader {
      return eszip_loader.load(specifier);
    }

    if specifier.scheme() == EXTENSION_SCHEME {
      let specifier = specifier.clone();
      return ende_core::ModuleLoadResponse::Async(
        async move { inner.load_extension(&specifier).await }.boxed_local(),
      );
    }

    if specifier.scheme() == ISOLATE_SCHEME && inner.shared.sandboxes.is_some()
    {
      return ende_core::ModuleLoadResponse::Sync(
        inner
          .load_sandbox_proxy(specifier, &options.requested_module_type)
          .map_err(|err| match maybe_referrer {
            Some(referrer) => JsErrorBox::new(
              err.get_class(),
              format!(
                "{err}\n    at {}:{}:{}",
                referrer.specifier,
                referrer.line_number,
                referrer.column_number
              ),
            ),
            None => err,
          }),
      );
    }
    if specifier.scheme() == crate::isolate::ENTRY_SCHEME
      && inner.sandbox.is_some()
    {
      return ende_core::ModuleLoadResponse::Sync(
        crate::isolate::parse_entry_specifier(specifier).and_then(|entry| {
          if !inner.in_own_sandbox(&entry) {
            return Err(JsErrorBox::type_error(format!(
              "\"{entry}\" isn't a module of this sandbox"
            )));
          }
          Ok(ModuleSource::new(
            ModuleType::JavaScript,
            ModuleSourceCode::String(
              crate::isolate::entry_module_code(&entry).into(),
            ),
            specifier,
            None,
          ))
        }),
      );
    }
    if let Err(err) =
      inner.check_sandboxed_load(specifier, &options.requested_module_type)
    {
      return ende_core::ModuleLoadResponse::Sync(Err(err));
    }
    if let Err(err) = inner
      .check_lint_plugin_data_import(specifier, &options.requested_module_type)
      .and_then(|()| {
        inner
          .check_outside_import(specifier, &options.requested_module_type)
          .map_err(JsErrorBox::from_err)
      })
    {
      return ende_core::ModuleLoadResponse::Sync(Err(match maybe_referrer {
        Some(referrer) => JsErrorBox::new(
          err.get_class(),
          format!(
            "{err}\n    at {}:{}:{}",
            referrer.specifier, referrer.line_number, referrer.column_number
          ),
        ),
        None => err,
      }));
    }
    // Code never loads from where a sandbox or extension may write, by its
    // real path, whatever the file is called (see
    // `ende_permissions::check_code_load`). Data imports aren't code.
    if specifier.scheme() == "file"
      && !matches!(
        options.requested_module_type,
        RequestedModuleType::Text
          | RequestedModuleType::Bytes
          | RequestedModuleType::Json
      )
      && let Ok(path) = deno_path_util::url_to_file_path(specifier)
      && let Err(message) =
        ende_runtime::ende_permissions::check_code_load(&path)
    {
      return ende_core::ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(
        message,
      )));
    }

    // Nor from a blob: URL a sandbox or extension created, on any other
    // thread (see `ende_web::check_object_url_code_load`).
    if specifier.scheme() == "blob"
      && !matches!(
        options.requested_module_type,
        RequestedModuleType::Text
          | RequestedModuleType::Bytes
          | RequestedModuleType::Json
      )
      && let Err(message) =
        ende_runtime::ende_web::check_object_url_code_load(specifier)
    {
      return ende_core::ModuleLoadResponse::Sync(Err(JsErrorBox::type_error(
        message,
      )));
    }

    self.0.loaded_files.borrow_mut().insert(specifier.clone());
    if let Some(used_elsewhere) = &inner.shared.used_elsewhere
      && specifier.scheme() == "file"
      && (inner.is_worker
        || options.requested_module_type != RequestedModuleType::None)
    {
      used_elsewhere.lock().insert(specifier.clone());
    }

    let specifier = specifier.clone();
    let maybe_referrer = maybe_referrer.cloned();

    if options.is_synchronous
      && let Some(result) =
        inner.try_load_inner_sync(&specifier, &options.requested_module_type)
    {
      return ende_core::ModuleLoadResponse::Sync(result);
    }

    ende_core::ModuleLoadResponse::Async(
      async move {
        inner
          .load_inner(
            &specifier,
            maybe_referrer.as_ref().map(|r| &r.specifier),
            &options.requested_module_type,
          )
          .await
          .map_err(|err| {
            let Some(referrer) = maybe_referrer else {
              return err;
            };
            let position = deno_graph::Position {
              line: referrer.line_number as usize - 1,
              character: referrer.column_number as usize - 1,
            };
            JsErrorBox::new(
              err.get_class(),
              format!(
                "{err}\n    at {}",
                format_range_with_colors(&deno_graph::Range {
                  specifier: referrer.specifier,
                  range: deno_graph::PositionRange {
                    start: position,
                    end: position
                  },
                  resolution_mode: None
                })
              ),
            )
          })
      }
      .boxed_local(),
    )
  }

  fn prepare_load(
    &self,
    specifier: &ModuleSpecifier,
    maybe_referrer: Option<String>,
    maybe_code: Option<String>,
    options: ModuleLoadOptions,
  ) -> Pin<Box<dyn Future<Output = Result<(), ModuleLoaderError>>>> {
    // always call this first unconditionally because it will be
    // decremented unconditionally in "finish_load"
    self.0.shared.in_flight_loads_tracker.increase();

    if matches!(
      options.requested_module_type,
      RequestedModuleType::Text
        | RequestedModuleType::Bytes
        | RequestedModuleType::Other(_)
    ) {
      // Text/Bytes imports skip graph preparation, so the file watcher's
      // graph reporter never sees them. For dynamic imports, register the
      // file directly with the watcher so editing it triggers a reload.
      // (Static text/bytes imports are picked up by the initial graph
      // build via deno_graph's asset/text edge analysis.)
      if options.is_dynamic_import
        && let Some(watcher_communicator) =
          self.0.shared.watcher_communicator.as_ref()
        && specifier.scheme() == "file"
        && let Ok(file_path) = specifier.to_file_path()
      {
        let _ = watcher_communicator.watch_paths(vec![file_path]);
      }
      return Box::pin(ende_core::futures::future::ready(Ok(())));
    }

    if self.0.shared.maybe_eszip_loader.is_some() {
      return Box::pin(ende_core::futures::future::ready(Ok(())));
    }

    // A dynamic import of a sandboxed module: the proxy loads from the app's
    // graph, so prepare the module itself there, as the app's own import.
    let specifier = if specifier.scheme() == ISOLATE_SCHEME
      && self.0.shared.sandboxes.is_some()
    {
      match crate::isolate::parse_proxy_specifier(specifier) {
        Ok((entry, _)) => entry,
        Err(err) => return Box::pin(std::future::ready(Err(err))),
      }
    } else if specifier.scheme() == crate::isolate::ENTRY_SCHEME
      && self.0.sandbox.is_some()
    {
      // The harness loading an entry through its wrapper (see
      // `crate::isolate::ENTRY_SCHEME`): prepare the entry.
      match crate::isolate::parse_entry_specifier(specifier) {
        Ok(entry) => entry,
        Err(err) => return Box::pin(std::future::ready(Err(err))),
      }
    } else {
      specifier.clone()
    };
    let inner = self.0.clone();
    let is_synchronous = options.is_synchronous;

    let future = async move {
      let graph_container = &inner.graph_container;
      let module_load_preparer = &inner.shared.module_load_preparer;
      // A sandbox's worker loading one of the sandbox's own modules: an
      // entry for the app (the harness's import), the main module of a
      // worker the sandbox started, or the sandbox's own dynamic import.
      // When the app's graph holds it, the worker's graph becomes the
      // sandbox's static graph from its roots, cut from the app's, which
      // fetched it; otherwise it is fetched as the app would fetch it. Either
      // way nothing else is in that graph, so whatever else the sandbox
      // loads is checked against its own permissions.
      let mut sandbox_own_root = false;
      if let (Some(own), Some(sandboxes)) =
        (inner.sandbox, &inner.shared.sandboxes)
      {
        let from_harness = options.is_dynamic_import
          && maybe_referrer.as_deref()
            == Some(sandboxes.harness_url(own).as_str());
        sandbox_own_root = inner.in_own_sandbox(&specifier);
        if from_harness && !sandbox_own_root {
          return Err(JsErrorBox::type_error(format!(
            "\"{specifier}\" isn't a module of the sandbox of isolate[\"{}\"]",
            sandboxes.matcher(own)
          )));
        }
        let main_graph = inner.shared.main_module_graph_container.graph();
        if sandbox_own_root && main_graph.get(&specifier).is_some() {
          let entries = {
            let mut entries = inner.sandbox_entries.borrow_mut();
            if !entries.contains(&specifier) {
              entries.push(specifier.clone());
            }
            entries.clone()
          };
          let mut update_permit = graph_container.acquire_update_permit().await;
          *update_permit.graph_mut() = main_graph.segment(&entries);
          update_permit.commit();
          return Ok(());
        }
      }
      // An extension's worker: its static graph is the one the app declared
      // and the registry already fetched, so it's built the same way, with
      // the loader permissions (imports only) and without type checking.
      // Anything it imports dynamically goes the usual way below, checked
      // against the extension's own permissions.
      if let Some(name) = inner.extension_name.as_deref()
        && !options.is_dynamic_import
      {
        // The worker's main module is the harness, which imports the
        // extension's source: that import must reach the source itself,
        // not whatever the app's import map makes of it.
        let extensions = &inner.shared.extensions;
        let source = extensions.source(name)?;
        extensions.check_source_resolution(name, &source, &specifier)?;
        let mut update_permit = graph_container.acquire_update_permit().await;
        let graph = update_permit.graph_mut();
        module_load_preparer
          .build_extension_graph(
            graph,
            specifier.clone(),
            inner.parent_permissions.clone(),
          )
          .await
          .map_err(JsErrorBox::from_err)?;
        module_load_preparer
          .write_lockfile()
          .map_err(JsErrorBox::from_err)?;
        crate::extensions::check_extension_graph_resolution(name, graph)?;
        graph.prune_types();
        update_permit.commit();
        return Ok(());
      }
      // A sandbox's own module the app's graph doesn't hold: loaded with
      // the sandbox's permissions plus reading its own folder.
      let own_code_permissions = match (sandbox_own_root, inner.sandbox) {
        (true, Some(own)) => inner
          .shared
          .sandboxes
          .as_ref()
          .map(|sandboxes| {
            sandboxes.own_code_permissions(own, &inner.permissions)
          })
          .transpose()?
          .flatten(),
        _ => None,
      };
      let permissions = if let Some(own_code) = &own_code_permissions {
        own_code
      } else if options.is_dynamic_import {
        &inner.permissions
      } else {
        &inner.parent_permissions
      };

      let allow_sloppy_imports_hints_for_unreferenced_roots =
        if options.is_dynamic_import {
          // This doesn't acquire a graph update permit because that will
          // clone the graph which is a bit slow.
          let mut graph = graph_container.graph();
          let has_prepared_dynamic_import = has_prepared_dynamic_import(
            &graph,
            &specifier,
            maybe_referrer.as_deref(),
          );
          // When the specifier is already in the graph then it means it
          // was previously loaded, so we can skip that and only check if
          // this part of the graph is valid.
          if !graph.roots.is_empty() && graph.get(&specifier).is_some() {
            let did_reload = inner
              .maybe_reload_dynamic(&graph, &specifier, permissions)
              .await
              .map_err(JsErrorBox::from_err)?;
            if did_reload {
              graph = inner.graph_container.graph();
            }

            log::debug!("Skipping prepare module load.");
            // roots are already validated so we can skip those
            if did_reload || !graph.roots.contains(&specifier) {
              module_load_preparer.graph_roots_valid(
                &graph,
                &[specifier],
                GraphRootsValidOptions {
                  allow_unknown_media_types: false,
                  allow_unknown_jsr_exports: false,
                  allow_sloppy_imports_hints_for_unreferenced_roots:
                    has_prepared_dynamic_import,
                  // (Ende only.) A dynamic import's error reaches the program.
                  allow_folder_hints: false,
                },
              )?;
            }
            return Ok(());
          }
          has_prepared_dynamic_import
        } else {
          true
        };

      let is_dynamic = options.is_dynamic_import || inner.is_worker; // consider workers as dynamic for permissions
      let lib = inner.lib;
      let mut update_permit = graph_container.acquire_update_permit().await;
      // For a blob/object-URL worker root, inject the captured blob's content
      // and media type so the graph builds from the synchronously-captured
      // bytes even if the object URL has since been revoked. Otherwise fall
      // back to any caller-provided source code.
      let captured_blob =
        inner
          .maybe_main_module_blob
          .as_ref()
          .filter(|(blob_specifier, _)| {
            maybe_code.is_none() && *blob_specifier == specifier
          });
      let (file_overrides, header_overrides) =
        if let Some((blob_specifier, blob)) = captured_blob {
          let bytes = blob.read_all().await;
          (
            HashMap::from([(blob_specifier.clone(), Arc::from(bytes))]),
            HashMap::from([(
              blob_specifier.clone(),
              HashMap::from([(
                "content-type".to_string(),
                blob.media_type.clone(),
              )]),
            )]),
          )
        } else {
          let file_overrides = maybe_code
            .map(|code| {
              HashMap::from([(specifier.clone(), Arc::from(code.into_bytes()))])
            })
            .unwrap_or_default();
          (file_overrides, HashMap::new())
        };
      // (Ende only.) The main thread's non-dynamic roots come from the
      // command line, not from the program (see `check_outside_import`).
      let is_entry_point = !is_dynamic
        && inner.extension_name.is_none()
        && inner.sandbox.is_none();
      if is_entry_point {
        inner.entry_points.borrow_mut().insert(specifier.clone());
      }
      let specifiers = &[specifier];
      {
        let graph = update_permit.graph_mut();
        module_load_preparer
          .prepare_module_load(
            graph,
            specifiers,
            PrepareModuleLoadOptions {
              is_dynamic,
              lib,
              permissions: permissions.clone(),
              file_permission_api_name: None,
              ext_overwrite: None,
              allow_unknown_media_types: false,
              allow_sloppy_imports_hints_for_unreferenced_roots,
              skip_graph_roots_validation: is_dynamic,
              file_content_overrides: file_overrides,
              file_header_overrides: header_overrides,
              project_folder: (inner.extension_name.is_none()
                && inner.sandbox.is_none())
              .then(|| inner.shared.project_folder.clone()),
              roots_are_entry_points: is_entry_point,
            },
          )
          .await
          .map_err(JsErrorBox::from_err)?;
        graph.prune_types();
        update_permit.commit();
      }

      if is_dynamic {
        inner
          .maybe_reload_dynamic(
            &graph_container.graph(),
            &specifiers[0],
            permissions,
          )
          .await
          .map_err(JsErrorBox::from_err)?;
        // always validate the graph roots because we skipped doing it above
        module_load_preparer.graph_roots_valid(
          &graph_container.graph(),
          specifiers,
          GraphRootsValidOptions {
            allow_unknown_media_types: false,
            allow_unknown_jsr_exports: false,
            allow_sloppy_imports_hints_for_unreferenced_roots,
            // (Ende only.) A dynamic import's error reaches the program.
            allow_folder_hints: false,
          },
        )?;
      }

      // A Web Worker's own statically analyzable remote imports must be checked
      // against the worker's own permissions, not the parent thread's to honor
      // the specified `ende.permissions.import` and match behavior with main
      // graph. Dynamic `import()` is already checked against the worker's
      // permissions while the graph is built.
      if inner.is_worker
        && inner.extension_name.is_none()
        && inner.sandbox.is_none()
        && !options.is_dynamic_import
      {
        let graph = graph_container.graph();
        for module in graph.modules() {
          let specifier = module.specifier();
          if matches!(specifier.scheme(), "http" | "https")
            && !graph.roots.contains(specifier)
            && let Err(err) = inner
              .permissions
              .check_specifier(specifier, CheckSpecifierKind::Static)
          {
            return Err(JsErrorBox::from_err(err));
          }
        }
      }

      // A module two rules claim, neither inside the other, runs nowhere.
      if let Some(sandboxes) = &inner.shared.sandboxes {
        sandboxes.check_unambiguous(&graph_container.graph())?;
      }

      // What the pins approved stays where it was approved: a package
      // doesn't move to another sandbox, or out of every sandbox, until
      // `ende install` approves that.
      if inner.sandbox.is_none()
        && inner.extension_name.is_none()
        && let Some(checks) = &inner.shared.pin_checks
      {
        checks.check(&graph_container.graph())?;
      }

      // The app's static graph is in: say which rules sandbox nothing, and
      // refuse a rule that may write where the app's modules live.
      if !inner.is_worker
        && !options.is_dynamic_import
        && let Some(sandboxes) = &inner.shared.sandboxes
      {
        let graph = graph_container.graph();
        sandboxes.check_write_grants_against_graph(&graph)?;
        sandboxes.warn_unmatched(&graph);
      }

      Ok(())
    };

    // when is_synchronous is true, the caller is only polling the future
    // without a tokio runtime, so we need to run it in a new runtime
    if is_synchronous {
      let result = run_future_in_new_runtime(future);
      Box::pin(std::future::ready(result))
    } else {
      Box::pin(future)
    }
  }

  fn finish_load(&self) {
    self
      .0
      .shared
      .in_flight_loads_tracker
      .decrease(&self.0.shared.parsed_source_cache);
  }

  fn get_code_cache(
    &self,
    specifier: &ModuleSpecifier,
    source: &str,
  ) -> Option<SourceCodeCacheInfo> {
    let cache = self.0.shared.code_cache.as_ref()?;
    // Key on the full source contents. V8 only checks the source length when
    // validating cached data, so an equal-length edit would otherwise be
    // served stale bytecode.
    //
    // This hashes a `&str` while `code_source_to_module_source` hashes a
    // `ModuleSourceCode`, so the two never share an entry. That's fine: this
    // path only ever sees residual `ext:`/`node:` specifiers, which never go
    // through `load()`.
    let source_hash = FastInsecureHasher::new_ende_versioned()
      .write_hashable(source)
      .finish();
    let data = cache
      .get_sync(specifier, code_cache::CodeCacheType::EsModule, source_hash)
      .inspect(|_| {
        // This log line is also used by tests.
        log::debug!(
          "V8 code cache hit for ES module: {specifier}, [{source_hash}]"
        );
      })
      .map(Cow::from);
    Some(SourceCodeCacheInfo {
      hash: source_hash,
      data,
    })
  }

  fn code_cache_ready(
    &self,
    specifier: ModuleSpecifier,
    source_hash: u64,
    code_cache: &[u8],
  ) -> Pin<Box<dyn Future<Output = ()>>> {
    if let Some(cache) = self.0.shared.code_cache.as_ref() {
      // This log line is also used by tests.
      log::debug!(
        "Updating V8 code cache for ES module: {specifier}, [{source_hash:?}]"
      );
      cache.set_sync(
        &specifier,
        code_cache::CodeCacheType::EsModule,
        source_hash,
        code_cache,
      );
    }
    std::future::ready(()).boxed_local()
  }

  fn get_source_map(&self, file_name: &str) -> Option<Cow<'_, [u8]>> {
    let specifier = resolve_url(file_name).ok()?;
    match specifier.scheme() {
      // we should only be looking for emits for schemes that denote external
      // modules, which the disk_cache supports
      "wasm" | "file" | "http" | "https" | "data" | "blob" => (),
      _ => return None,
    }

    // Load the prepared module and extract inline source map
    let graph = self.0.graph_container.graph();
    let source = self
      .0
      .shared
      .module_loader
      .load_prepared_module_for_source_map_sync(&graph, &specifier)
      .ok()??;
    source_map_from_code(source.source.as_bytes()).map(Cow::Owned)
  }

  fn load_external_source_map(
    &self,
    source_map_url: &str,
  ) -> Option<Cow<'_, [u8]>> {
    let specifier = resolve_url(source_map_url).ok()?;
    let file = self.0.read_for_source_map(&specifier)?;
    Some(Cow::Owned(file.source.to_vec()))
  }

  // todo(dsherret): this method is actually only to determine whether
  // to show the filename in the stack traces so we should rename it
  // to something more clear that reflects that
  fn source_map_source_exists(&self, source_url: &str) -> Option<bool> {
    resolve_url(source_url).ok()?;
    Some(true)
  }

  fn get_source_mapped_source_line(
    &self,
    file_name: &str,
    line_number: usize,
  ) -> Option<String> {
    let specifier = resolve_url(file_name).ok()?;
    let graph = self.0.graph_container.graph();

    let code = match graph.get(&specifier) {
      Some(deno_graph::Module::Js(module)) => &module.source.text,
      Some(deno_graph::Module::Json(module)) => &module.source.text,
      Some(
        deno_graph::Module::Wasm(_)
        | deno_graph::Module::Npm(_)
        | deno_graph::Module::Node(_)
        | deno_graph::Module::External(_),
      ) => {
        return None;
      }
      None => {
        // Not in graph, try to read from file system (for source-mapped original files)
        let file = self.0.read_for_source_map(&specifier)?;
        return extract_source_line(
          &String::from_utf8_lossy(&file.source),
          line_number,
        );
      }
    };

    extract_source_line(code, line_number)
  }
}

/// Extracts a specific line from source code text.
fn extract_source_line(text: &str, line_number: usize) -> Option<String> {
  // Do NOT use .lines(): it skips the terminating empty line.
  // (due to internally using_terminator() instead of .split())
  match text.split('\n').nth(line_number) {
    Some(line) => Some(line.to_string()),
    None => Some(format!(
      "{} Couldn't format source line: Line {} is out of bounds (source may have changed at runtime)",
      crate::colors::yellow("Warning"),
      line_number + 1,
    )),
  }
}

/// Holds the `ModuleGraph` in workers.
#[derive(Clone)]
struct WorkerModuleGraphContainer {
  // Allow only one request to update the graph data at a time,
  // but allow other requests to read from it at any time even
  // while another request is updating the data.
  update_queue: Rc<ende_core::unsync::TaskQueue>,
  inner: Rc<RefCell<Arc<ModuleGraph>>>,
}

impl WorkerModuleGraphContainer {
  pub fn new(module_graph: Arc<ModuleGraph>) -> Self {
    Self {
      update_queue: Default::default(),
      inner: Rc::new(RefCell::new(module_graph)),
    }
  }
}

impl ModuleGraphContainer for WorkerModuleGraphContainer {
  async fn acquire_update_permit(&self) -> impl ModuleGraphUpdatePermit {
    let permit = self.update_queue.acquire().await;
    WorkerModuleGraphUpdatePermit {
      permit,
      inner: self.inner.clone(),
      graph: (**self.inner.borrow()).clone(),
    }
  }

  fn graph(&self) -> Arc<ModuleGraph> {
    self.inner.borrow().clone()
  }
}

struct WorkerModuleGraphUpdatePermit {
  permit: ende_core::unsync::TaskQueuePermit,
  inner: Rc<RefCell<Arc<ModuleGraph>>>,
  graph: ModuleGraph,
}

impl ModuleGraphUpdatePermit for WorkerModuleGraphUpdatePermit {
  fn graph_mut(&mut self) -> &mut ModuleGraph {
    &mut self.graph
  }

  fn commit(self) {
    *self.inner.borrow_mut() = Arc::new(self.graph);
    drop(self.permit); // explicit drop for clarity
  }
}

#[derive(Debug, Default)]
pub struct EszipModuleLoader {
  files: HashMap<ModuleSpecifier, Arc<[u8]>>,
}

impl EszipModuleLoader {
  pub async fn create(script: &str, cwd: &Path) -> Result<Self, AnyError> {
    // entrypoint#path1,path2,...
    let (_entrypoint, files) = script
      .split_once("#")
      .with_context(|| "eszip: invalid script string")?;

    // TODO: handle paths that contain ','
    let files = files.split(",").collect::<Vec<_>>();
    let mut loaded_eszips = FuturesOrdered::new();
    for path in files {
      let file = tokio::fs::File::open(path).await?;
      let eszip = BufReader::new(file.compat());
      let path = path.to_string();

      loaded_eszips.push_back(async move {
        let (eszip, loader) = EszipV2::parse(eszip)
          .await
          .with_context(|| format!("Error parsing eszip header at {}", path))?;
        loader
          .await
          .with_context(|| format!("Error loading eszip at {}", path))?;
        Ok(eszip)
      });
    }
    // At this point all eszips are fully loaded
    let loaded_eszips: Vec<Result<EszipV2, AnyError>> =
      loaded_eszips.collect::<Vec<_>>().await;

    let mut loader = Self::default();

    for loaded_eszip_result in loaded_eszips {
      let loaded_eszip = loaded_eszip_result?;
      let specifiers = loaded_eszip.specifiers();
      loader.files.reserve(specifiers.len());

      for specifier in specifiers {
        let module = loaded_eszip.get_module(&specifier).unwrap();
        let source = module.take_source().await.unwrap();
        let resolved_specifier = resolve_url_or_path(&specifier, cwd)?;
        let prev = loader.files.insert(resolved_specifier, source);
        assert!(prev.is_none());
      }
    }

    Ok(loader)
  }

  pub fn load_import_map_value(
    &self,
    specifier: &ModuleSpecifier,
  ) -> Result<serde_json::Value, AnyError> {
    match self.files.get(specifier) {
      Some(bytes) => Ok(serde_json::from_slice(bytes.as_ref())?),
      None => bail!("Import map not found in eszip: {}", specifier),
    }
  }

  fn load(&self, specifier: &ModuleSpecifier) -> ende_core::ModuleLoadResponse {
    match self.files.get(specifier) {
      Some(source) => {
        let module_source = ModuleSource::new(
          ModuleType::JavaScript,
          ModuleSourceCode::Bytes(ende_core::ModuleCodeBytes::Arc(
            source.clone(),
          )),
          specifier,
          None,
        );
        ende_core::ModuleLoadResponse::Sync(Ok(module_source))
      }
      None => ende_core::ModuleLoadResponse::Sync(Err(JsErrorBox::generic(
        "Module not found",
      ))),
    }
  }
}

/// Runs the future to completion in a new tokio runtime.
///
/// This is used for synchronous module loading (require ESM) where ende_core is blocking
/// the main thread and polling the future. In this case, tasks in the current runtime
/// aren't being processed, so we can get around this by creating a new runtime.
fn run_future_in_new_runtime<F, R>(future: F) -> R
where
  F: Future<Output = R> + 'static,
  R: Send + 'static,
{
  // SAFETY: few points here...
  // 1. The future is moved entirely to the new thread before any execution
  // 2. The future executes exclusively on that single thread
  // 3. The original thread waits (joins) until completion
  // 4. No concurrent access to the future's captured state occurs
  // 5. HOWEVER: Any thread local state won't work properly... which could
  //    possibly cause issues.
  let masked = unsafe { ende_core::unsync::MaskFutureAsSend::new(future) };

  std::thread::scope(|s| {
    s.spawn(move || {
      let rt = create_basic_runtime();
      rt.block_on(masked).into_inner()
    })
    .join()
    .unwrap()
  })
}

#[cfg(test)]
mod tests {
  use deno_graph::ast::ParsedSourceStore;

  use super::*;

  #[tokio::test]
  async fn test_inflight_module_loads_tracker() {
    let tracker = InFlightModuleLoadsTracker {
      loads_number: Default::default(),
      cleanup_task_timeout: 10,
      cleanup_task_handle: Default::default(),
    };

    let specifier = ModuleSpecifier::parse("file:///a.js").unwrap();
    let source = "const a = 'hello';";
    let parsed_source_cache = Arc::new(ParsedSourceCache::default());
    let parsed_source = parsed_source_cache
      .remove_or_parse_module(&specifier, MediaType::JavaScript, source.into())
      .unwrap();
    parsed_source_cache.set_parsed_source(specifier, parsed_source);

    assert_eq!(parsed_source_cache.len(), 1);
    assert!(tracker.cleanup_task_handle.lock().is_none());
    tracker.increase();
    tracker.increase();
    assert!(tracker.cleanup_task_handle.lock().is_none());
    tracker.decrease(&parsed_source_cache);
    assert!(tracker.cleanup_task_handle.lock().is_none());
    tracker.decrease(&parsed_source_cache);
    assert!(tracker.cleanup_task_handle.lock().is_some());
    assert_eq!(parsed_source_cache.len(), 1);
    tracker.increase();
    assert!(tracker.cleanup_task_handle.lock().is_none());
    assert_eq!(parsed_source_cache.len(), 1);
    tracker.decrease(&parsed_source_cache);
    // Rather long timeout, but to make sure CI is not flaking on it.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(parsed_source_cache.len(), 0);
  }
}
