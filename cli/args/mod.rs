// Copyright 2018-2026 the Deno authors. MIT license.

mod flags;
mod flags_net;

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use deno_ast::MediaType;
use deno_ast::ModuleSpecifier;
use deno_graph::GraphKind;
use deno_semver::StackString;
use deno_terminal::colors;
use ende_cache_dir::file_fetcher::CacheSetting;
pub use ende_config::ende_json::BenchConfig;
pub use ende_config::ende_json::CompilerOptions;
pub use ende_config::ende_json::ConfigFile;
pub use ende_config::ende_json::CoverageThresholds;
use ende_config::ende_json::ExtensionPermissions;
use ende_config::ende_json::FmtConfig;
pub use ende_config::ende_json::FmtOptionsConfig;
pub use ende_config::ende_json::LintRulesConfig;
use ende_config::ende_json::PermissionConfigValue;
use ende_config::ende_json::PermissionsObjectWithBase;
pub use ende_config::ende_json::ProseWrap;
use ende_config::ende_json::TestConfig;
use ende_config::ende_json::UNSUPPORTED_UNSTABLE_FEATURES;
pub use ende_config::glob::FilePatterns;
pub use ende_config::workspace::TsTypeLib;
use ende_config::workspace::Workspace;
use ende_config::workspace::WorkspaceDirLintConfig;
use ende_config::workspace::WorkspaceDirectory;
use ende_config::workspace::WorkspaceDirectoryRc;
use ende_config::workspace::WorkspaceLintConfig;
use ende_core::anyhow::Context;
use ende_core::anyhow::bail;
use ende_core::error::AnyError;
use ende_lib::args::has_flag_env_var;
use ende_lib::standalone::binary::SIDECAR_GRANT_PREFIX;
use ende_lib::standalone::binary::sidecar_grant_name;
use ende_lib::version::ENDE_VERSION_INFO;
use ende_lib::worker::StorageKeyResolver;
use ende_resolver::factory::resolve_jsr_url;
use ende_runtime::ende_permissions::AllowRunDescriptor;
use ende_runtime::ende_permissions::PathDescriptor;
use ende_runtime::ende_permissions::PermissionsContainer;
use ende_runtime::ende_permissions::PermissionsOptions;
use ende_runtime::ende_permissions::ProjectFolder;
use ende_telemetry::OtelConfig;
pub use flags::*;
use once_cell::sync::Lazy;
use thiserror::Error;

use crate::sys::CliSys;
use crate::util::fs::canonicalize_path;
use crate::util::path::resolve_url_or_path_normalized;

pub type CliLockfile = ende_resolver::lockfile::LockfileLock<CliSys>;

pub fn jsr_url() -> &'static Url {
  static JSR_URL: Lazy<Url> = Lazy::new(|| resolve_jsr_url(&CliSys::default()));

  &JSR_URL
}

pub fn jsr_api_url() -> &'static Url {
  static JSR_API_URL: Lazy<Url> = Lazy::new(|| {
    let mut jsr_api_url = jsr_url().clone();
    jsr_api_url.set_path("api/");
    jsr_api_url
  });

  &JSR_API_URL
}

pub struct WorkspaceBenchOptions {
  pub filter: Option<String>,
  pub json: bool,
  pub no_run: bool,
  pub permit_no_files: bool,
}

impl WorkspaceBenchOptions {
  pub fn resolve(bench_flags: &BenchFlags) -> Self {
    Self {
      filter: bench_flags.filter.clone(),
      json: bench_flags.json,
      no_run: bench_flags.no_run,
      permit_no_files: bench_flags.permit_no_files,
    }
  }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BenchOptions {
  pub files: FilePatterns,
}

impl BenchOptions {
  pub fn resolve(bench_config: BenchConfig, _bench_flags: &BenchFlags) -> Self {
    // this is the same, but keeping the same pattern as everywhere else for the future
    Self {
      files: bench_config.files,
    }
  }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct UnstableFmtOptions {
  pub component: bool,
  pub sql: bool,
}

#[derive(Clone, Debug)]
pub struct FmtOptions {
  pub options: FmtOptionsConfig,
  pub unstable: UnstableFmtOptions,
  pub files: FilePatterns,
}

impl Default for FmtOptions {
  fn default() -> Self {
    Self::new_with_base(PathBuf::from("/"))
  }
}

impl FmtOptions {
  pub fn new_with_base(base: PathBuf) -> Self {
    Self {
      options: FmtOptionsConfig::default(),
      unstable: Default::default(),
      files: FilePatterns::new_with_base(base),
    }
  }

  pub fn resolve(
    fmt_config: FmtConfig,
    unstable: UnstableFmtOptions,
    fmt_flags: &FmtFlags,
  ) -> Self {
    Self {
      options: resolve_fmt_options(fmt_flags, fmt_config.options),
      unstable: UnstableFmtOptions {
        component: unstable.component || fmt_flags.unstable_component,
        sql: unstable.sql || fmt_flags.unstable_sql,
      },
      files: fmt_config.files,
    }
  }
}

fn resolve_fmt_options(
  fmt_flags: &FmtFlags,
  mut options: FmtOptionsConfig,
) -> FmtOptionsConfig {
  if let Some(use_tabs) = fmt_flags.use_tabs {
    options.use_tabs = Some(use_tabs);
  }

  if let Some(line_width) = fmt_flags.line_width {
    options.line_width = Some(line_width.get());
  }

  if let Some(indent_width) = fmt_flags.indent_width {
    options.indent_width = Some(indent_width.get());
  }

  if let Some(single_quote) = fmt_flags.single_quote {
    options.single_quote = Some(single_quote);
  }

  if let Some(prose_wrap) = &fmt_flags.prose_wrap {
    options.prose_wrap = Some(match prose_wrap.as_str() {
      "always" => ProseWrap::Always,
      "never" => ProseWrap::Never,
      "preserve" => ProseWrap::Preserve,
      // validators in `flags.rs` makes other values unreachable
      _ => unreachable!(),
    });
  }

  if let Some(no_semis) = &fmt_flags.no_semicolons {
    options.semi_colons = Some(!no_semis);
  }

  // `--no-editorconfig` takes precedence over the ende.json
  // `useEditorConfig` field. When the flag is absent the config value
  // (or its `None` default of "on") is left untouched.
  if fmt_flags.no_editorconfig {
    options.use_editor_config = Some(false);
  }

  options
}

#[derive(Clone, Debug)]
pub struct WorkspaceTestOptions {
  pub doc: bool,
  pub no_run: bool,
  pub fail_fast: Option<NonZeroUsize>,
  pub permit_no_files: bool,
  pub filter: Option<String>,
  pub shuffle: Option<u64>,
  pub retry: u32,
  pub repeats: u32,
  pub shard: Option<(usize, usize)>,
  pub concurrent_jobs: NonZeroUsize,
  pub trace_leaks: bool,
  pub sanitize_ops: bool,
  pub sanitize_resources: bool,
  pub reporter: TestReporterConfig,
  pub junit_path: Option<String>,
  pub hide_stacktraces: bool,
  pub update_snapshots: bool,
}

impl WorkspaceTestOptions {
  pub fn resolve(
    test_flags: &TestFlags,
    test_config: Option<&TestConfig>,
  ) -> Self {
    // The CLI flag, env var, and config layers are enable-only: any of them
    // setting `true` turns the sanitizer on, and none of them can turn it
    // back off. To disable a sanitizer that was enabled by one of these
    // layers, opt out from JS via `Ende.test.sanitizer({ ops: false })` at
    // the module level, or `{ sanitizeOps: false }` on the individual test.
    let config_sanitize_ops =
      test_config.and_then(|c| c.sanitize_ops).unwrap_or(false);
    let config_sanitize_resources = test_config
      .and_then(|c| c.sanitize_resources)
      .unwrap_or(false);
    Self {
      permit_no_files: test_flags.permit_no_files,
      concurrent_jobs: parallelism_count(test_flags.parallel),
      doc: test_flags.doc,
      fail_fast: test_flags.fail_fast,
      filter: test_flags.filter.clone(),
      no_run: test_flags.no_run,
      shuffle: test_flags.shuffle,
      retry: test_flags.retry,
      repeats: test_flags.repeats,
      shard: test_flags.shard,
      trace_leaks: test_flags.trace_leaks,
      sanitize_ops: test_flags.sanitize_ops
        || ende_env::var("ENDE_TEST_SANITIZE_OPS").ok().as_deref() == Some("1")
        || config_sanitize_ops,
      sanitize_resources: test_flags.sanitize_resources
        || ende_env::var("ENDE_TEST_SANITIZE_RESOURCES")
          .ok()
          .as_deref()
          == Some("1")
        || config_sanitize_resources,
      reporter: test_flags.reporter,
      junit_path: test_flags.junit_path.clone(),
      hide_stacktraces: test_flags.hide_stacktraces,
      update_snapshots: test_flags.update_snapshots,
    }
  }
}

#[derive(Debug, Clone)]
pub struct TestOptions {
  pub files: FilePatterns,
}

impl TestOptions {
  pub fn resolve(test_config: TestConfig, _test_flags: &TestFlags) -> Self {
    // Sanitizer options from the config are consumed in
    // WorkspaceTestOptions::resolve via CliOptions::resolve_workspace_test_options
    Self {
      files: test_config.files,
    }
  }
}

#[derive(Clone, Copy, Default, Debug)]
pub enum LintReporterKind {
  #[default]
  Pretty,
  Json,
  Compact,
}

#[derive(Clone, Debug)]
pub struct WorkspaceLintOptions {
  pub reporter_kind: LintReporterKind,
}

impl WorkspaceLintOptions {
  pub fn resolve(
    lint_config: &WorkspaceLintConfig,
    lint_flags: &LintFlags,
  ) -> Result<Self, AnyError> {
    let mut maybe_reporter_kind = if lint_flags.json {
      Some(LintReporterKind::Json)
    } else if lint_flags.compact {
      Some(LintReporterKind::Compact)
    } else {
      None
    };

    if maybe_reporter_kind.is_none() {
      // Flag not set, so try to get lint reporter from the config file.
      maybe_reporter_kind = match lint_config.report.as_deref() {
        Some("json") => Some(LintReporterKind::Json),
        Some("compact") => Some(LintReporterKind::Compact),
        Some("pretty") => Some(LintReporterKind::Pretty),
        Some(_) => {
          bail!("Invalid lint report type in config file")
        }
        None => None,
      }
    }
    Ok(Self {
      reporter_kind: maybe_reporter_kind.unwrap_or_default(),
    })
  }
}

#[derive(Clone, Debug)]
pub struct LintOptions {
  pub rules: LintRulesConfig,
  pub files: FilePatterns,
  pub fix: bool,
  pub plugins: Vec<Url>,
}

impl Default for LintOptions {
  fn default() -> Self {
    Self::new_with_base(PathBuf::from("/"))
  }
}

impl LintOptions {
  pub fn new_with_base(base: PathBuf) -> Self {
    Self {
      rules: Default::default(),
      files: FilePatterns::new_with_base(base),
      fix: false,
      plugins: vec![],
    }
  }

  pub fn resolve(
    lint_config: WorkspaceDirLintConfig,
    lint_flags: &LintFlags,
  ) -> Result<Self, AnyError> {
    let rules = resolve_lint_rules_options(
      lint_config.rules,
      lint_flags.maybe_rules_tags.clone(),
      lint_flags.maybe_rules_include.clone(),
      lint_flags.maybe_rules_exclude.clone(),
    );

    let mut plugins = lint_config.plugins;
    plugins.sort_unstable();

    Ok(Self {
      files: lint_config.files,
      rules,
      fix: lint_flags.fix,
      plugins,
    })
  }
}

fn resolve_lint_rules_options(
  config_rules: LintRulesConfig,
  mut maybe_rules_tags: Option<Vec<String>>,
  mut maybe_rules_include: Option<Vec<String>>,
  mut maybe_rules_exclude: Option<Vec<String>>,
) -> LintRulesConfig {
  // Try to get configured rules. CLI flags take precedence
  // over config file, i.e. if there's `rules.include` in config file
  // and `--rules-include` CLI flag, only the flag value is taken into account.
  if maybe_rules_include.is_none() {
    maybe_rules_include = config_rules.include;
  }
  if maybe_rules_exclude.is_none() {
    maybe_rules_exclude = config_rules.exclude;
  }
  if maybe_rules_tags.is_none() {
    maybe_rules_tags = config_rules.tags;
  }

  LintRulesConfig {
    exclude: maybe_rules_exclude,
    include: maybe_rules_include,
    tags: maybe_rules_tags,
  }
}

pub struct WorkspaceMainModuleResolver {
  workspace_resolver: Arc<ende_resolver::workspace::WorkspaceResolver<CliSys>>,
}

impl WorkspaceMainModuleResolver {
  pub fn new(
    workspace_resolver: Arc<
      ende_resolver::workspace::WorkspaceResolver<CliSys>,
    >,
  ) -> Self {
    Self { workspace_resolver }
  }
}
impl WorkspaceMainModuleResolver {
  fn resolve_main_module(
    &self,
    specifier: &str,
    cwd: &Url,
  ) -> Result<Url, AnyError> {
    let resolution = self.workspace_resolver.resolve(
      specifier,
      cwd,
      ende_resolver::workspace::ResolutionKind::Execution,
    )?;
    let url = match resolution {
      ende_resolver::workspace::MappedResolution::Normal {
        specifier, ..
      } => specifier,
      ende_resolver::workspace::MappedResolution::WorkspaceJsrPackage {
        specifier,
        ..
      } => specifier,
    };

    Ok(url)
  }
}

/// Holds the resolved options of many sources used by subcommands
/// and provides some helper function for creating common objects.
#[derive(Debug)]
pub struct CliOptions {
  // the source of the options is a detail the rest of the
  // application need not concern itself with, so keep these private
  flags: Arc<Flags>,
  initial_cwd: PathBuf,
  main_module_cell: std::sync::OnceLock<Result<ModuleSpecifier, AnyError>>,
  pub start_dir: Arc<WorkspaceDirectory>,
}

impl CliOptions {
  pub fn new(
    flags: Arc<Flags>,
    initial_cwd: PathBuf,
    start_dir: Arc<WorkspaceDirectory>,
  ) -> Result<Self, AnyError> {
    if let Some(insecure_allowlist) =
      flags.unsafely_ignore_certificate_errors.as_ref()
    {
      let domains = if insecure_allowlist.is_empty() {
        "for all hostnames".to_string()
      } else {
        format!("for: {}", insecure_allowlist.join(", "))
      };
      let msg =
        format!("DANGER: TLS certificate validation is disabled {}", domains);
      {
        log::error!("{}", colors::yellow(msg));
      }
    }

    Ok(Self {
      flags,
      initial_cwd,
      main_module_cell: std::sync::OnceLock::new(),
      start_dir,
    })
  }

  pub fn from_flags(
    flags: Arc<Flags>,
    initial_cwd: PathBuf,
    start_dir: Arc<WorkspaceDirectory>,
  ) -> Result<Self, AnyError> {
    for diagnostic in start_dir.workspace.diagnostics() {
      log::warn!("{} {}", colors::yellow("Warning"), diagnostic);
    }
    log::debug!("Finished config loading.");

    Self::new(flags, initial_cwd, start_dir)
  }

  #[inline(always)]
  pub fn initial_cwd(&self) -> &Path {
    &self.initial_cwd
  }

  #[inline(always)]
  pub fn workspace(&self) -> &Arc<Workspace> {
    &self.start_dir.workspace
  }

  pub fn graph_kind(&self) -> GraphKind {
    match self.sub_command() {
      EndeSubcommand::Add(_) => GraphKind::All,
      EndeSubcommand::Cache(_) => GraphKind::All,
      EndeSubcommand::Check(_) => GraphKind::TypesOnly,
      EndeSubcommand::Ci(_) => GraphKind::All,
      EndeSubcommand::Install(InstallFlags::Local(_)) => GraphKind::All,
      // These edit the dependency requirements and then re-resolve them into
      // the lockfile. A code-only graph never walks `import type` edges, so
      // the packages reached only that way would be left out of the lockfile
      // they rewrite.
      EndeSubcommand::Outdated(_) => GraphKind::All,
      EndeSubcommand::Remove(_) => GraphKind::All,
      _ => graph_kind(self.type_check_mode()),
    }
  }

  /// The render backend of the desktop build in progress (see
  /// `InternalFlags::desktop_backend`). `None` outside `ende desktop`.
  pub fn desktop_backend(&self) -> Option<&str> {
    self.flags.internal.desktop_backend.as_deref()
  }

  /// (Ende only.) Whether the desktop app is built to be run by this
  /// `ende desktop` (`--hmr`, `--inspect`).
  pub fn is_desktop_dev_run(&self) -> bool {
    self.flags.internal.is_desktop_dev_run
  }

  /// Whether this builds a desktop app: `ende desktop`, or the compile it
  /// runs.
  pub fn is_desktop_build(&self) -> bool {
    self.flags.internal.is_desktop
      || matches!(self.flags.subcommand, EndeSubcommand::Desktop(_))
  }

  pub fn ts_type_lib_window(&self) -> TsTypeLib {
    if self.flags.internal.is_desktop {
      TsTypeLib::EndeDesktop
    } else {
      TsTypeLib::EndeWindow
    }
  }

  pub fn ts_type_lib_worker(&self) -> TsTypeLib {
    TsTypeLib::EndeWorker
  }

  pub fn cache_setting(&self) -> CacheSetting {
    if self.flags.cached_only {
      CacheSetting::Only
    } else if !self.flags.cache_blocklist.is_empty() {
      CacheSetting::ReloadSome(self.flags.cache_blocklist.clone())
    } else if self.flags.reload {
      CacheSetting::ReloadAll
    } else {
      CacheSetting::Use
    }
  }

  /// Resolve the specifier for a specified import map.
  ///
  /// This will NOT include the config file if it
  /// happens to be an import map.
  pub fn resolve_specified_import_map_specifier(
    &self,
  ) -> Result<Option<ModuleSpecifier>, ImportMapSpecifierResolveError> {
    resolve_import_map_specifier(
      self.flags.import_map_path.as_deref(),
      self.workspace().root_ende_json().map(|c| c.as_ref()),
      &self.initial_cwd,
    )
  }

  pub fn serve_port(&self) -> Option<u16> {
    if let EndeSubcommand::Serve(flags) = self.sub_command() {
      Some(flags.port)
    } else {
      None
    }
  }

  pub fn serve_host(&self) -> Option<String> {
    if let EndeSubcommand::Serve(flags) = self.sub_command() {
      Some(flags.host.clone())
    } else {
      None
    }
  }

  pub fn eszip(&self) -> bool {
    self.flags.eszip
  }

  pub fn otel_config(&self) -> OtelConfig {
    self.flags.otel_config()
  }

  pub fn no_legacy_abort(&self) -> bool {
    self.flags.no_legacy_abort()
      || self.workspace().has_unstable("no-legacy-abort")
  }

  pub fn env_file_names(
    &self,
  ) -> impl DoubleEndedIterator<Item = &'_ str> + '_ {
    self
      .flags
      .env_file
      .as_ref()
      .into_iter()
      .flatten()
      .map(|name| name.as_str())
  }

  pub fn possible_env_file_paths_for_watch(
    &self,
  ) -> impl Iterator<Item = PathBuf> {
    self
      .env_file_names()
      .flat_map(|env_file| {
        ende_dotenv::candidate_paths(&self.initial_cwd, env_file)
      })
      .filter_map(|p| canonicalize_path(&p).ok())
  }

  pub fn preload_modules(&self) -> Result<Vec<ModuleSpecifier>, AnyError> {
    self.preload_modules_with_resolver(None)
  }

  pub fn preload_modules_with_resolver(
    &self,
    resolver: Option<&WorkspaceMainModuleResolver>,
  ) -> Result<Vec<ModuleSpecifier>, AnyError> {
    if self.flags.preload.is_empty() {
      return Ok(vec![]);
    }

    let mut modules = Vec::with_capacity(self.flags.preload.len());
    for preload_specifier in self.flags.preload.iter() {
      let default_resolve = || {
        resolve_url_or_path_normalized(preload_specifier, self.initial_cwd())
          .map_err(|e| e.into())
      };
      modules.push(self.resolve_main_module_with_resolver_if_bare(
        preload_specifier,
        resolver,
        default_resolve,
      )?);
    }

    Ok(modules)
  }

  fn resolve_main_module_with_resolver_if_bare(
    &self,
    raw_specifier: &str,
    resolver: Option<&WorkspaceMainModuleResolver>,
    default_resolve: impl Fn() -> Result<ModuleSpecifier, AnyError>,
  ) -> Result<ModuleSpecifier, AnyError> {
    match resolver {
      Some(resolver)
        if !raw_specifier.starts_with('.')
          && !Path::new(raw_specifier).is_absolute() =>
      {
        let cwd = deno_path_util::url_from_directory_path(self.initial_cwd())?;
        resolver
          .resolve_main_module(raw_specifier, &cwd)
          .or_else(|_| default_resolve())
      }
      _ => default_resolve(),
    }
  }

  pub fn resolve_main_module_with_resolver(
    &self,
    resolver: Option<&WorkspaceMainModuleResolver>,
  ) -> Result<&ModuleSpecifier, AnyError> {
    self
      .main_module_cell
      .get_or_init(|| {
        Ok(match &self.flags.subcommand {
          EndeSubcommand::Compile(compile_flags) => {
            resolve_url_or_path_normalized(
              &compile_flags.source_file,
              self.initial_cwd(),
            )?
          }
          EndeSubcommand::Desktop(desktop_flags) => {
            resolve_url_or_path_normalized(
              &desktop_flags.source_file,
              self.initial_cwd(),
            )?
          }
          EndeSubcommand::Eval(_) => {
            let specifier = format!(
              "./$ende$eval.{}",
              self.flags.ext.as_deref().unwrap_or("mts")
            );
            deno_path_util::resolve_path(&specifier, self.initial_cwd())?
          }
          EndeSubcommand::Repl(_) => deno_path_util::resolve_path(
            "./$ende$repl.mts",
            self.initial_cwd(),
          )?,
          EndeSubcommand::Run(run_flags) => {
            if run_flags.is_stdin() {
              let specifier = format!(
                "./$ende$stdin.{}",
                self.flags.ext.as_deref().unwrap_or("mts")
              );
              deno_path_util::resolve_path(&specifier, self.initial_cwd())?
            } else {
              self.resolve_main_module_with_resolver_if_bare(
                &run_flags.script,
                resolver,
                || self.resolve_entrypoint_path(&run_flags.script),
              )?
            }
          }
          EndeSubcommand::Serve(run_flags) => self
            .resolve_main_module_with_resolver_if_bare(
              &run_flags.script,
              resolver,
              || self.resolve_entrypoint_path(&run_flags.script),
            )?,
          _ => {
            bail!("No main module.")
          }
        })
      })
      .as_ref()
      .map_err(|err| ende_core::anyhow::anyhow!("{}", err))
  }

  /// Resolves the `run` / `serve` entrypoint `script`. A local file is
  /// resolved to its real path, so a symlinked entrypoint's relative imports
  /// resolve next to the file it points to, as Node does for its main module.
  fn resolve_entrypoint_path(
    &self,
    script: &str,
  ) -> Result<ModuleSpecifier, AnyError> {
    let mut url = resolve_url_or_path_normalized(script, self.initial_cwd())?;
    if url.scheme() == "file"
      && let Ok(path) = url.to_file_path()
      && let Ok(real_path) = canonicalize_path(&path)
      && real_path != path
    {
      url = deno_path_util::url_from_file_path(&real_path)?;
    }
    Ok(url)
  }

  pub fn resolve_main_module(&self) -> Result<&ModuleSpecifier, AnyError> {
    self.resolve_main_module_with_resolver(None)
  }

  /// (Ende only.) Where the program may import code or data without read
  /// access: the folder of the workspace's `ende.json` (members are inside
  /// it; `links` elsewhere don't widen it) when it holds the entry point,
  /// else the entry point's folder. The entry point is the main module, or
  /// the current folder for subcommands without one (`test`, `bench`). A
  /// config given elsewhere with `--config` (as `ende install` does) doesn't
  /// move it. Empty for a remote main module without a config, or when that
  /// folder is `/`, the home folder or holds it. For `ende lint`, whose
  /// plugins have no read access, its messages don't suggest `--allow-read`.
  pub fn project_folder(&self) -> ProjectFolder {
    let home =
      sys_traits::EnvHomeDir::env_home_dir(&sys_traits::impls::RealSys);
    // Not `resolve_main_module()`: that would fix the main module before
    // the subcommand resolves it with its import map.
    let entry_dir = match self.main_module_cell.get() {
      Some(Ok(main)) => deno_path_util::url_to_file_path(main)
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf)),
      Some(Err(_)) | None => Some(self.initial_cwd().to_path_buf()),
    };
    let config_dir = self
      .workspace()
      .root_ende_json()
      .and_then(|config| {
        deno_path_util::url_to_file_path(&config.specifier).ok()
      })
      .and_then(|path| path.parent().map(Path::to_path_buf));
    let dir = match (config_dir, entry_dir) {
      (Some(config_dir), Some(entry_dir)) => {
        if ProjectFolder::new(&config_dir, home.as_deref()).contains(&entry_dir)
        {
          config_dir
        } else {
          entry_dir
        }
      }
      (Some(dir), None) | (None, Some(dir)) => dir,
      (None, None) => return ProjectFolder::default(),
    };
    let folder = ProjectFolder::new(&dir, home.as_deref());
    // `ende lint` runs code only in its plugins, which can't be given read
    // access.
    if matches!(self.sub_command(), EndeSubcommand::Lint(_)) {
      folder.for_lint_plugins()
    } else {
      folder
    }
  }

  /// (Ende only.) Refuses, before anything reads them, the `what` (test or
  /// bench) files `specifiers` holds that come from the config
  /// (`test.include`, `bench.include`) and are outside the project folder,
  /// unless the program may read them: only files named on the command
  /// line (`named`) are entry points that may be outside it.
  pub fn check_config_named_files<'a>(
    &self,
    specifiers: impl IntoIterator<Item = &'a ModuleSpecifier>,
    named: &[String],
    permissions: &PermissionsContainer,
    what: &str,
  ) -> Result<(), AnyError> {
    let named = ende_config::glob::PathOrPatternSet::from_include_relative_path_or_patterns(
      self.initial_cwd(),
      named,
    )?;
    let project_folder = self.project_folder();
    for specifier in specifiers {
      let Ok(path) = deno_path_util::url_to_file_path(specifier) else {
        continue;
      };
      if named.matches_path(&path) || project_folder.contains(&path) {
        continue;
      }
      permissions.check_import_outside_project(specifier, || {
        project_folder
          .outside_message(&path, &format!("is a {what} file the config names"))
      })?;
    }
    Ok(())
  }

  /// (Ende only.) Whether this subcommand runs the code its module graphs
  /// hold, so their imports from outside the project folder need read
  /// access (see `project_folder`). Tools that only read the code (`check`,
  /// `info`, `doc`, …) don't gate them.
  pub fn runs_code(&self) -> bool {
    matches!(
      self.sub_command(),
      EndeSubcommand::Run(_)
        | EndeSubcommand::Serve(_)
        | EndeSubcommand::Test(_)
        | EndeSubcommand::Bench(_)
        | EndeSubcommand::Eval(_)
        | EndeSubcommand::Repl(_)
    )
  }

  pub fn resolve_file_header_overrides(
    &self,
  ) -> HashMap<ModuleSpecifier, HashMap<String, String>> {
    let maybe_main_specifier = self.resolve_main_module().ok();
    let maybe_content_type = self.flags.ext.as_ref().and_then(|ext| {
      let media_type = MediaType::from_filename(&format!("file.{}", ext));
      media_type.as_content_type()
    });

    if let (Some(main_specifier), Some(content_type)) =
      (maybe_main_specifier, maybe_content_type)
    {
      HashMap::from([(
        main_specifier.clone(),
        HashMap::from([("content-type".to_string(), content_type.to_string())]),
      )])
    } else {
      HashMap::default()
    }
  }

  pub fn resolve_storage_key_resolver(&self) -> StorageKeyResolver {
    if let Some(location) = &self.flags.location {
      StorageKeyResolver::from_flag(location)
    } else if let Some(ende_json) = self.start_dir.member_or_root_ende_json() {
      StorageKeyResolver::from_config_file_url(&ende_json.specifier)
    } else {
      StorageKeyResolver::new_use_main_module()
    }
  }

  pub fn vendor_dir_path(&self) -> Option<&PathBuf> {
    self.workspace().vendor_dir_path()
  }

  pub fn resolve_inspector_server_options(
    &self,
  ) -> Option<(SocketAddr, &'static str, InspectPublishUid)> {
    let host = self
      .flags
      .inspect
      .or(self.flags.inspect_brk)
      .or(self.flags.inspect_wait)?;

    Some((
      host,
      ENDE_VERSION_INFO.user_agent,
      self.flags.inspect_publish_uid.unwrap_or_default(),
    ))
  }

  pub fn resolve_fmt_options_for_members(
    &self,
    fmt_flags: &FmtFlags,
  ) -> Result<Vec<(WorkspaceDirectoryRc, FmtOptions)>, AnyError> {
    let cli_arg_patterns =
      resolve_file_patterns(&fmt_flags.files, self.initial_cwd())?;
    let member_configs = self
      .workspace()
      .resolve_fmt_config_for_members(&cli_arg_patterns)?;
    let unstable = self.resolve_config_unstable_fmt_options();
    let mut result = Vec::with_capacity(member_configs.len());
    for (ctx, config) in member_configs {
      let options = FmtOptions::resolve(config, unstable.clone(), fmt_flags);
      result.push((ctx, options));
    }
    Ok(result)
  }

  pub fn resolve_config_unstable_fmt_options(&self) -> UnstableFmtOptions {
    let workspace = self.workspace();
    UnstableFmtOptions {
      component: workspace.has_unstable("fmt-component"),
      sql: workspace.has_unstable("fmt-sql"),
    }
  }

  pub fn resolve_workspace_lint_options(
    &self,
    lint_flags: &LintFlags,
  ) -> Result<WorkspaceLintOptions, AnyError> {
    let lint_config = self.workspace().to_lint_config()?;
    WorkspaceLintOptions::resolve(&lint_config, lint_flags)
  }

  pub fn resolve_lint_options_for_members(
    &self,
    lint_flags: &LintFlags,
    maybe_import_map: Option<&import_map::ImportMap>,
  ) -> Result<Vec<(WorkspaceDirectoryRc, LintOptions)>, AnyError> {
    let cli_arg_patterns =
      resolve_file_patterns(&lint_flags.files, self.initial_cwd())?;
    let member_configs = self
      .workspace()
      .resolve_lint_config_for_members_with_import_map(
        &cli_arg_patterns,
        maybe_import_map,
      )?;
    let mut result = Vec::with_capacity(member_configs.len());
    for (ctx, config) in member_configs {
      let options = LintOptions::resolve(config, lint_flags)?;
      result.push((ctx, options));
    }
    Ok(result)
  }

  /// Resolves the coverage thresholds configured in `ende.json`'s `coverage`
  /// section. CLI flags are layered on top of this by the caller.
  pub fn resolve_coverage_thresholds(
    &self,
  ) -> Result<CoverageThresholds, AnyError> {
    Ok(self.start_dir.to_coverage_config()?.thresholds)
  }

  pub fn resolve_workspace_test_options(
    &self,
    test_flags: &TestFlags,
  ) -> WorkspaceTestOptions {
    // Get sanitizer config from ende.json if available
    let test_config = self
      .start_dir
      .to_test_config(FilePatterns::new_with_base(
        self.initial_cwd().to_path_buf(),
      ))
      .ok();
    WorkspaceTestOptions::resolve(test_flags, test_config.as_ref())
  }

  pub fn resolve_test_options_for_members(
    &self,
    test_flags: &TestFlags,
  ) -> Result<Vec<(WorkspaceDirectoryRc, TestOptions)>, AnyError> {
    let cli_arg_patterns =
      resolve_file_patterns(&test_flags.files, self.initial_cwd())?;
    let workspace_dir_configs = self
      .workspace()
      .resolve_test_config_for_members(&cli_arg_patterns)?;
    let mut result = Vec::with_capacity(workspace_dir_configs.len());
    for (member_dir, config) in workspace_dir_configs {
      let options = TestOptions::resolve(config, test_flags);
      result.push((member_dir, options));
    }
    Ok(result)
  }

  pub fn resolve_workspace_bench_options(
    &self,
    bench_flags: &BenchFlags,
  ) -> WorkspaceBenchOptions {
    WorkspaceBenchOptions::resolve(bench_flags)
  }

  pub fn resolve_bench_options_for_members(
    &self,
    bench_flags: &BenchFlags,
  ) -> Result<Vec<(WorkspaceDirectoryRc, BenchOptions)>, AnyError> {
    let cli_arg_patterns =
      resolve_file_patterns(&bench_flags.files, self.initial_cwd())?;
    let workspace_dir_configs = self
      .workspace()
      .resolve_bench_config_for_members(&cli_arg_patterns)?;
    let mut result = Vec::with_capacity(workspace_dir_configs.len());
    for (member_dir, config) in workspace_dir_configs {
      let options = BenchOptions::resolve(config, bench_flags);
      result.push((member_dir, options));
    }
    Ok(result)
  }

  /// Vector of user script CLI arguments.
  pub fn argv(&self) -> &Vec<String> {
    &self.flags.argv
  }

  pub fn ca_data(&self) -> &Option<CaData> {
    &self.flags.ca_data
  }

  pub fn ca_stores(&self) -> &Option<Vec<String>> {
    &self.flags.ca_stores
  }

  pub fn coverage_dir(&self) -> Option<PathBuf> {
    match &self.flags.subcommand {
      EndeSubcommand::Test(test) => test
        .coverage_dir
        .as_ref()
        .map(|dir| self.initial_cwd.join(dir))
        .or_else(|| ende_env::var_os("ENDE_COVERAGE_DIR").map(PathBuf::from)),
      EndeSubcommand::Run(flags) => flags
        .coverage_dir
        .as_ref()
        .map(|dir| self.initial_cwd.join(dir))
        .or_else(|| ende_env::var_os("ENDE_COVERAGE_DIR").map(PathBuf::from)),
      _ => None,
    }
  }

  pub fn cpu_prof_dir(&self) -> Option<PathBuf> {
    self.flags.cpu_prof.as_ref().map(|f| {
      f.dir
        .as_ref()
        .map(|d| self.initial_cwd.join(d))
        .unwrap_or_else(|| self.initial_cwd.clone())
    })
  }

  pub fn cpu_prof_name(&self) -> Option<String> {
    self.flags.cpu_prof.as_ref().and_then(|f| f.name.clone())
  }

  pub fn cpu_prof_interval(&self) -> u32 {
    self
      .flags
      .cpu_prof
      .as_ref()
      .and_then(|f| f.interval)
      .unwrap_or(1000)
  }

  pub fn cpu_prof_md(&self) -> bool {
    self.flags.cpu_prof.as_ref().is_some_and(|f| f.md)
  }

  pub fn cpu_prof_flamegraph(&self) -> bool {
    self.flags.cpu_prof.as_ref().is_some_and(|f| f.flamegraph)
  }

  pub fn enable_testing_features(&self) -> bool {
    self.flags.enable_testing_features
  }

  pub fn ext_flag(&self) -> &Option<String> {
    &self.flags.ext
  }

  pub fn has_hmr(&self) -> bool {
    self.flags.watch.as_ref().is_some_and(|watch| watch.hmr)
  }

  /// If the --inspect or --inspect-brk flags are used.
  pub fn is_inspecting(&self) -> bool {
    self.flags.inspect.is_some()
      || self.flags.inspect_brk.is_some()
      || self.flags.inspect_wait.is_some()
  }

  pub fn inspect_brk(&self) -> bool {
    self.flags.inspect_brk.is_some()
  }

  pub fn inspect_wait(&self) -> bool {
    self.flags.inspect_wait.is_some()
  }

  pub fn log_level(&self) -> Option<log::Level> {
    self.flags.log_level
  }

  pub fn is_quiet(&self) -> bool {
    self
      .log_level()
      .map(|l| l == log::Level::Error)
      .unwrap_or(false)
  }

  pub fn location_flag(&self) -> &Option<Url> {
    &self.flags.location
  }

  pub fn no_remote(&self) -> bool {
    self.flags.no_remote
  }

  pub fn permissions_options(&self) -> Result<PermissionsOptions, AnyError> {
    self.permissions_options_for_dir(&self.start_dir)
  }

  pub fn permissions_options_for_dir(
    &self,
    dir: &WorkspaceDirectory,
  ) -> Result<PermissionsOptions, AnyError> {
    let config_permissions = self.resolve_config_permissions_for_dir(dir)?;
    let permissions_options = flags_to_permissions_options(
      &self.flags.permissions,
      config_permissions,
    )?;
    // (Ende only.)
    let (mut permissions_options, dropped) =
      drop_sidecar_grants(permissions_options, self.is_desktop_build())?;
    if !dropped.is_empty() {
      static WARNED: std::sync::Once = std::sync::Once::new();
      WARNED.call_once(|| {
        log::warn!(
          "{} {}",
          colors::yellow("Warning"),
          sidecar_grants_ignored_message(&dropped)
        );
      });
    }
    self.augment_import_permissions(&mut permissions_options);
    self.augment_extension_deny_write(&mut permissions_options);
    if let EndeSubcommand::Serve(serve_flags) = &self.flags.subcommand {
      augment_permissions_with_serve_flags(
        &mut permissions_options,
        serve_flags,
      )?;
    }
    Ok(permissions_options)
  }

  /// Permissions options holding nothing but the resolved `deny_import` rules.
  ///
  /// Used to build the deny-only permissions the module fetcher checks
  /// resolved addresses against. Deliberately not `permissions_options`:
  ///
  /// - that augments `allow_import` from the main module, whose resolution is
  ///   then cached in `main_module_cell`. Running before the workspace
  ///   resolver exists would cache a bare specifier as a file path.
  /// - `Permissions::from_options` re-resolves `allow_run`, which logs for
  ///   each entry it cannot resolve. Keeping the other fields empty avoids
  ///   duplicating that output.
  ///
  /// A permission set that cannot be resolved is an error rather than an
  /// empty deny list: these rules decide whether code may be loaded at all, so
  /// failing to read them has to fail the command, not quietly load the code.
  /// Callers that build options whose config cannot see the user's `-P` set
  /// (`ende x` generates a temp `ende.json`) are responsible for carrying the
  /// resolved rules over themselves — see `x::resolve_import_deny_rules`.
  pub fn import_deny_permissions_options(
    &self,
  ) -> Result<PermissionsOptions, AnyError> {
    let config_permissions =
      self.resolve_config_permissions_for_dir(&self.start_dir)?;
    let all = flags_to_permissions_options(
      &self.flags.permissions,
      config_permissions,
    )?;
    Ok(PermissionsOptions {
      deny_import: all.deny_import,
      ..Default::default()
    })
  }

  fn resolve_config_permissions_for_dir<'a>(
    &self,
    dir: &'a WorkspaceDirectory,
  ) -> Result<Option<&'a PermissionsObjectWithBase>, AnyError> {
    let config_permissions = if let Some(name) = &self.flags.permission_set {
      if name.is_empty() {
        let maybe_subcommand_permissions = match &self.flags.subcommand {
          EndeSubcommand::Bench(_) => dir.to_bench_permissions_config()?,
          EndeSubcommand::Compile(_) | EndeSubcommand::Desktop(_) => {
            dir.to_compile_permissions_config()?
          }
          EndeSubcommand::Test(_) => dir.to_test_permissions_config()?,
          _ => None,
        };
        match maybe_subcommand_permissions {
          Some(permissions) => Some(permissions),
          // do not error when the default set doesn't exist in order
          // to allow providing `-P` unconditionally
          None => dir.to_permissions_config()?.sets.get("default"),
        }
      } else {
        Some(dir.to_permissions_config()?.get(name)?)
      }
    } else {
      if !self.flags.has_permission() {
        let set_config_permission_name = match &self.flags.subcommand {
          EndeSubcommand::Bench(_) => dir
            .to_bench_permissions_config()?
            .filter(|permissions| !permissions.permissions.is_empty())
            .map(|permissions| ("Bench", &permissions.base)),
          EndeSubcommand::Compile(_) | EndeSubcommand::Desktop(_) => dir
            .to_compile_permissions_config()?
            .filter(|permissions| !permissions.permissions.is_empty())
            .map(|permissions| ("Compile", &permissions.base)),
          EndeSubcommand::Test(_) => dir
            .to_test_permissions_config()?
            .filter(|permissions| !permissions.permissions.is_empty())
            .map(|permissions| ("Test", &permissions.base)),
          _ => None,
        };
        if let Some((name, config_file_url)) = set_config_permission_name {
          // prevent people from wasting time wondering why benches/tests are failing
          bail!(
            "{} permissions were found in the config file. Did you mean to run with `-P` or a permission flag?\n    at {}",
            name,
            config_file_url
          );
        }
      }

      None
    };
    Ok(config_permissions)
  }

  /// The app may not write into a local extension's directory: the source
  /// there decides the extension's manifest, so an app that could rewrite it
  /// could give itself the extension's grant. (A subprocess, with
  /// `--allow-run`, can still change files, as with any Ende permission;
  /// the lockfile is meant to pin local extension sources by hash.)
  /// Whether `--no-lock` was given on the command line.
  pub fn no_lock_flag(&self) -> bool {
    self.flags.no_lock
  }

  fn augment_extension_deny_write(&self, options: &mut PermissionsOptions) {
    // (Ende only.) The root's extensions, whatever a member declares: their
    // folders stay protected while a member's `extensions` are refused.
    let Ok(config) = self.workspace().to_root_extensions_config() else {
      // reported when an extension is imported
      return;
    };
    let project_root = self.workspace().root_dir_path();
    let mut directories = Vec::new();
    for (name, extension) in &config.extensions {
      // An extension whose folder holds the project can't load (the error
      // comes on import); locking the project for the app would only get in
      // its way.
      if crate::extensions::check_extension_directory(
        name,
        &extension.source,
        &project_root,
      )
      .is_err()
      {
        continue;
      }
      if let Some(dir) =
        crate::extensions::extension_directory(&extension.source)
      {
        options
          .deny_write
          .get_or_insert_with(Vec::new)
          .push(dir.to_string_lossy().into_owned());
        directories.push((dir, name.clone()));
      }
    }
    ende_runtime::ende_permissions::set_extension_directories(directories);
    if config.extensions.is_empty() {
      return;
    }
    // The files that declare and pin the extensions: app code that could
    // write them could approve a wider grant, or swap pinned code, for
    // itself. Ende writes the lockfile itself, outside these permissions.
    // (A subprocess started with --allow-run is, as always, unrestricted.)
    let mut pinned = Vec::new();
    if let Some(config_file) = self.workspace().root_ende_json()
      && let Ok(path) = deno_path_util::url_to_file_path(&config_file.specifier)
    {
      pinned.push((
        path,
        "declares this app's extensions. Edit it outside the app, then run `ende install`",
      ));
    }
    if let Some(path) = self.lockfile_path() {
      pinned.push((
        path,
        "pins this app's extensions. Run `ende install` to change it",
      ));
    }
    if let Some(vendor) = self.vendor_dir_path() {
      pinned.push((
        vendor.clone(),
        "holds this app's vendored code, which pins its extensions' remote modules. Change it outside the app",
      ));
    }
    let deny_write = options.deny_write.get_or_insert_with(Vec::new);
    let mut reasons = Vec::new();
    for (path, reason) in pinned {
      deny_write.push(path.to_string_lossy().into_owned());
      let real = crate::util::fs::canonicalize_path_maybe_not_exists(&path)
        .unwrap_or(path);
      reasons.push((real, reason.to_string()));
    }
    ende_runtime::ende_permissions::set_extension_pinned_paths(reasons);
  }

  /// The lockfile this run uses, if any.
  fn lockfile_path(&self) -> Option<PathBuf> {
    if self.flags.no_lock {
      None
    } else if let Some(lock) = &self.flags.lock {
      Some(self.initial_cwd.join(lock))
    } else {
      self
        .workspace()
        .resolve_lockfile_path(&CliSys::default())
        .ok()
        .flatten()
    }
  }

  /// The files and folders Ende reads to set up a run, which could change
  /// what code runs or how the process is configured, so no sandbox
  /// (`isolate` in ende.json) or extension may write them, even when
  /// granted write access: the config files (the workspace's, its members'
  /// and its links'), the folders of linked packages, the import map
  /// (named by the flag or the config), the lockfile, the vendor folder,
  /// `node_modules`, env files, the TLS certificate file, and lint plugin
  /// files. (The module cache and the compiler options' sources are added
  /// by the factory, which knows them.)
  pub fn sandbox_protected_paths(&self) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for config_file in self.workspace().resolver_ende_jsons() {
      if let Ok(path) = deno_path_util::url_to_file_path(&config_file.specifier)
      {
        paths.push(path);
      }
      // Lint plugins are code `ende lint` runs.
      if let Ok(lint) = config_file.to_lint_config() {
        for plugin in &lint.options.plugins {
          if let Ok(url) = plugin.base.join(&plugin.specifier)
            && url.scheme() == "file"
            && let Ok(path) = deno_path_util::url_to_file_path(&url)
          {
            paths.push(path);
          }
        }
      }
    }
    // Linked packages are code the app loads.
    for url in self.workspace().link_folders().keys() {
      if let Ok(path) = deno_path_util::url_to_file_path(url) {
        paths.push(path);
      }
    }
    if let Ok(Some(specifier)) = self.resolve_specified_import_map_specifier()
      && let Ok(path) = deno_path_util::url_to_file_path(&specifier)
    {
      paths.push(path);
    }
    // The import map the config's "importMap" names.
    if let Ok(Some(path)) = self.workspace().to_import_map_path() {
      paths.push(path);
    }
    // Env files can set ENDE_DIR, proxies, auth tokens and certificates.
    for name in self.env_file_names() {
      paths.extend(
        ende_dotenv::candidate_paths(&self.initial_cwd, name)
          .map(|path| path.into_owned()),
      );
    }
    // The running executable, and the repository's .git folder, whose
    // hooks git runs with the user's privileges.
    paths.extend(executable_and_repository_paths(
      &self.workspace().root_dir_path(),
    ));
    // The TLS certificate file, by flag or environment.
    if let Some(CaData::File(path)) = &self.flags.ca_data {
      paths.push(self.initial_cwd.join(path));
    }
    // (`ENDE_CERT` falls back to `DENO_CERT`.)
    if let Ok(path) = ende_env::var("ENDE_CERT")
      && !path.is_empty()
      && !path.starts_with("base64:")
    {
      paths.push(self.initial_cwd.join(path));
    }
    paths.extend(self.lockfile_path());
    paths.extend(self.vendor_dir_path().cloned());
    // Code the app may load from a `node_modules` folder of the workspace.
    for url in self.workspace().config_folders().keys() {
      if let Ok(folder) = deno_path_util::url_to_file_path(url) {
        paths.push(folder.join("node_modules"));
      }
    }
    paths
  }

  /// The scripts and programs the tasks of the workspace (root and
  /// members) run, by task name, as `crate::task_runner::paths_named_by`
  /// finds them, resolved against the folder of the config that declares
  /// the task. `ende task` runs them with the user's privileges, so no
  /// sandbox may write them. Data a task reads or writes isn't listed.
  pub fn task_named_paths(&self) -> Vec<(String, PathBuf)> {
    let mut paths = Vec::new();
    for (url, folder) in self.workspace().config_folders() {
      let (Some(config), Ok(dir)) =
        (&folder.ende_json, deno_path_util::url_to_file_path(url))
      else {
        continue;
      };
      let Ok(Some(tasks)) = config.to_tasks_config() else {
        continue;
      };
      for (name, task) in &tasks {
        if let Some(command) = &task.command {
          paths.extend(
            crate::task_runner::paths_named_by(command, &dir)
              .into_iter()
              .map(|path| (name.clone(), path)),
          );
        }
      }
    }
    paths
  }

  /// What each sandbox's and extension's scoped write grant names, by who
  /// holds it (`isolate["…"]` or `extension "…"`). An unscoped extension
  /// grant is left out: it covers everything, and the install notice says
  /// it can escape.
  pub fn labelled_write_grants(&self) -> Vec<(String, PathBuf)> {
    let mut grants = Vec::new();
    if let Ok(config) = self.workspace().to_isolate_config() {
      for (matcher, rule) in &config.rules {
        if let Ok(grant) =
          extension_grant_permissions_options(&rule.permissions)
        {
          for entry in grant.allow_write.iter().flatten() {
            grants
              .push((format!("isolate[\"{matcher}\"]"), PathBuf::from(entry)));
          }
        }
      }
    }
    if let Ok(extensions) = self.workspace().to_root_extensions_config() {
      for (name, extension) in &extensions.extensions {
        if let Ok(grant) =
          extension_grant_permissions_options(&extension.permissions)
        {
          for entry in grant.allow_write.iter().flatten() {
            grants
              .push((format!("extension \"{name}\""), PathBuf::from(entry)));
          }
        }
      }
    }
    grants
  }

  fn augment_import_permissions(&self, options: &mut PermissionsOptions) {
    // do not add if the user specified --allow-all or --allow-import
    if options.allow_import.is_none() {
      options.allow_import = Some(self.implicit_allow_import());
    }
  }

  fn implicit_allow_import(&self) -> Vec<String> {
    // allow importing from anywhere when using cached only
    if self.cache_setting() == CacheSetting::Only {
      vec![] // allow all imports
    } else {
      // implicitly allow some trusted hosts and the CLI arg urls
      let cli_arg_urls = self.get_cli_arg_urls();
      let builtin_allowed_import_hosts = [
        "jsr.io:443",
        "esm.sh:443",
        "raw.esm.sh:443",
        "cdn.jsdelivr.net:443",
        "raw.githubusercontent.com:443",
        "gist.githubusercontent.com:443",
      ];
      let mut imports = Vec::with_capacity(
        builtin_allowed_import_hosts.len() + cli_arg_urls.len() + 1,
      );
      imports
        .extend(builtin_allowed_import_hosts.iter().map(|s| s.to_string()));
      // also add the JSR_URL env var
      if let Some(jsr_host) = allow_import_host_from_url(jsr_url())
        && jsr_host != "jsr.io:443"
      {
        imports.push(jsr_host);
      }
      // include the cli arg urls
      for url in cli_arg_urls {
        if let Some(host) = allow_import_host_from_url(&url) {
          imports.push(host);
        }
      }
      imports
    }
  }

  fn get_cli_arg_urls(&self) -> Vec<Cow<'_, Url>> {
    fn files_to_urls(files: &[String]) -> Vec<Cow<'_, Url>> {
      files.iter().filter_map(|f| file_to_url(f)).collect()
    }

    fn file_to_url(file: &str) -> Option<Cow<'_, Url>> {
      Url::parse(file).ok().map(Cow::Owned)
    }

    self
      .resolve_main_module()
      .ok()
      .map(|url| vec![Cow::Borrowed(url)])
      .or_else(|| match &self.flags.subcommand {
        EndeSubcommand::Cache(cache_flags) => {
          Some(files_to_urls(&cache_flags.files))
        }
        EndeSubcommand::Check(check_flags) => {
          Some(files_to_urls(&check_flags.files))
        }
        EndeSubcommand::Grants(grants_flags) => {
          Some(files_to_urls(&grants_flags.files))
        }
        EndeSubcommand::Install(InstallFlags::Global(flags)) => flags
          .module_urls
          .first()
          .and_then(|url| file_to_url(url))
          .map(|url| vec![url]),
        EndeSubcommand::Install(InstallFlags::Local(
          InstallFlagsLocal::Entrypoints(flags),
        )) => Some(files_to_urls(&flags.entrypoints)),
        EndeSubcommand::Doc(DocFlags {
          source_files: DocSourceFileFlag::Paths(paths),
          ..
        }) => Some(files_to_urls(paths)),
        EndeSubcommand::Info(InfoFlags {
          file: Some(file), ..
        }) => file_to_url(file).map(|url| vec![url]),
        _ => None,
      })
      .unwrap_or_default()
  }

  pub fn reload_flag(&self) -> bool {
    self.flags.reload
  }

  pub fn seed(&self) -> Option<u64> {
    self.flags.seed
  }

  pub fn sub_command(&self) -> &EndeSubcommand {
    &self.flags.subcommand
  }

  pub fn trace_ops(&self) -> &Option<Vec<String>> {
    &self.flags.trace_ops
  }

  pub fn type_check_mode(&self) -> TypeCheckMode {
    self.flags.type_check_mode
  }

  pub fn unsafely_ignore_certificate_errors(&self) -> &Option<Vec<String>> {
    &self.flags.unsafely_ignore_certificate_errors
  }

  pub fn unstable_raw_imports(&self) -> bool {
    self.flags.unstable_config.raw_imports
      || self.workspace().has_unstable("raw-imports")
  }

  pub fn unstable_lazy_dynamic_imports(&self) -> bool {
    self.flags.unstable_config.lazy_dynamic_imports
      || self.workspace().has_unstable("lazy-dynamic-imports")
  }

  /// `--unstable-tsc7` or `"unstable": ["tsc7"]`: type-check with the
  /// bundled TypeScript 7 compiler.
  pub fn unstable_tsc7(&self) -> bool {
    self
      .flags
      .unstable_config
      .features
      .iter()
      .any(|f| f == "tsc7")
      || self.workspace().has_unstable("tsc7")
  }

  pub fn unstable_sloppy_imports(&self) -> bool {
    self.flags.unstable_config.sloppy_imports
      || self.workspace().has_unstable("sloppy-imports")
  }

  pub fn unstable_features(&self) -> Vec<&str> {
    let from_config_file = self.workspace().unstable_features();
    let unstable_features = from_config_file
      .iter()
      .map(|s| s.as_str())
      .chain(
        self
          .flags
          .unstable_config
          .features
          .iter()
          .filter(|f| !from_config_file.contains(f))
          .map(|s| s.as_str()),
      )
      .collect::<Vec<_>>();

    if !unstable_features.is_empty() {
      let all_valid_unstable_flags: Vec<&str> = ende_runtime::UNSTABLE_FEATURES
        .iter()
        .map(|feature| feature.name)
        .chain(["fmt-component", "fmt-sql"])
        .collect();

      // check and warn if the unstable flag of config file isn't supported, by
      // iterating through the vector holding the unstable flags. Features
      // removed from Ende already got a workspace diagnostic.
      for unstable_value_from_config_file in &unstable_features {
        if !all_valid_unstable_flags.contains(unstable_value_from_config_file)
          && !UNSUPPORTED_UNSTABLE_FEATURES
            .contains(unstable_value_from_config_file)
        {
          log::warn!(
            "{} '{}' isn't a valid unstable feature",
            colors::yellow("Warning"),
            unstable_value_from_config_file
          );
        }
      }
    }

    unstable_features
  }

  /// Returns unstable feature flags as CLI arguments (e.g., "--unstable-unsafe-proto").
  /// This includes features from both CLI flags and config file. Features that
  /// are only valid in `ende.json` (e.g. `fmt-component`, `fmt-sql`) and don't
  /// have a registered CLI flag are filtered out, otherwise child processes
  /// spawned with these args (e.g. via `ende x`) would reject them with
  /// "unexpected argument".
  pub fn unstable_args(&self) -> Vec<String> {
    let cli_flag_names: std::collections::HashSet<&str> =
      ende_runtime::UNSTABLE_FEATURES
        .iter()
        .map(|f| f.name)
        .collect();
    self
      .unstable_features()
      .into_iter()
      .filter(|f| cli_flag_names.contains(*f))
      .map(|f| format!("--unstable-{}", f))
      .collect()
  }

  pub fn v8_flags(&self) -> &Vec<String> {
    &self.flags.v8_flags
  }

  /// The code cache is disabled while collecting coverage, because V8
  /// compiles a module loaded from the code cache without block coverage
  /// counters, and then reports every line of its top-level code as
  /// covered.
  pub fn code_cache_enabled(&self) -> bool {
    self.flags.code_cache_enabled && self.coverage_dir().is_none()
  }

  pub fn watch_paths(&self) -> Vec<PathBuf> {
    let mut full_paths = Vec::new();
    if let Some(WatchFlagsWithPaths { paths, .. }) = &self.flags.watch {
      full_paths.extend(paths.iter().map(|path| self.initial_cwd.join(path)));
    }

    if let Some(env_file_names) = &self.flags.env_file {
      // Only watch the exact environment files specified
      full_paths.extend(
        env_file_names
          .iter()
          .map(|name| self.initial_cwd.join(name)),
      );
    }

    if let Ok(Some(import_map_path)) = self
      .resolve_specified_import_map_specifier()
      .map(|ms| ms.and_then(|ref s| s.to_file_path().ok()))
    {
      full_paths.push(import_map_path);
    }

    for (_, folder) in self.workspace().config_folders() {
      if let Some(ende_json) = &folder.ende_json
        && ende_json.specifier.scheme() == "file"
        && let Ok(path) = ende_json.specifier.to_file_path()
      {
        full_paths.push(path);
      }
    }

    full_paths
  }
}

#[derive(Debug, Error)]
#[error("Bad URL for import map.")]
pub struct ImportMapSpecifierResolveError {
  #[source]
  source: deno_path_util::ResolveUrlOrPathError,
}

fn resolve_import_map_specifier(
  maybe_import_map_path: Option<&str>,
  maybe_config_file: Option<&ConfigFile>,
  current_dir: &Path,
) -> Result<Option<Url>, ImportMapSpecifierResolveError> {
  if let Some(import_map_path) = maybe_import_map_path {
    if let Some(config_file) = &maybe_config_file
      && config_file.json.import_map.is_some()
    {
      log::warn!(
        "{} the configuration file \"{}\" contains an entry for \"importMap\" that is being ignored.",
        colors::yellow("Warning"),
        config_file.specifier,
      );
    }
    let specifier =
      deno_path_util::resolve_url_or_path(import_map_path, current_dir)
        .map_err(|source| ImportMapSpecifierResolveError { source })?;
    Ok(Some(specifier))
  } else {
    Ok(None)
  }
}

/// (Ende only.) `ENDE_HTTP_TIMEOUT`: seconds to wait on a server, 0 for no
/// limit. `None` when it isn't set.
pub fn http_timeout_from_env() -> Result<Option<u64>, AnyError> {
  match ende_env::var("ENDE_HTTP_TIMEOUT") {
    Ok(value) => parse_http_timeout_env(&value).map(Some),
    Err(_) => Ok(None),
  }
}

fn parse_http_timeout_env(value: &str) -> Result<u64, AnyError> {
  value.trim().parse::<u64>().map_err(|_| {
    ende_core::anyhow::anyhow!(
      "ENDE_HTTP_TIMEOUT must be a number of seconds (0 for no timeout), not \"{value}\""
    )
  })
}

/// Resolves the no_prompt value based on the cli flags and environment.
pub fn resolve_no_prompt(flags: &PermissionFlags) -> bool {
  flags.no_prompt || has_flag_env_var(&CliSys::default(), "ENDE_NO_PROMPT")
}

pub fn config_to_deno_graph_workspace_member(
  config: &ConfigFile,
) -> Result<deno_graph::WorkspaceMember, AnyError> {
  let name: StackString = match &config.json.name {
    Some(name) => name.as_str().into(),
    None => bail!("Missing 'name' field in config file."),
  };
  let version = match &config.json.version {
    Some(version) => {
      Some(deno_semver::Version::parse_standard(version).with_context(
        || format!("Invalid 'version' field in '{}'", config.specifier),
      )?)
    }
    None => None,
  };
  Ok(deno_graph::WorkspaceMember {
    base: config.specifier.join("./").unwrap(),
    name,
    version,
    exports: config.to_exports_config()?.into_map(),
  })
}

pub fn get_default_v8_flags() -> Vec<String> {
  vec![
    "--stack-size=1024".to_string(),
    "--external-memory-max-reasonable-size=0".to_string(),
  ]
}

pub fn parallelism_count(parallel: bool) -> NonZeroUsize {
  parallel
    .then(|| {
      if let Ok(value) = ende_env::var("ENDE_JOBS") {
        value.parse::<NonZeroUsize>().ok()
      } else {
        std::thread::available_parallelism().ok()
      }
    })
    .flatten()
    .unwrap_or_else(|| NonZeroUsize::new(1).unwrap())
}

/// Gets the --allow-import host from the provided url
fn allow_import_host_from_url(url: &Url) -> Option<String> {
  let host = url.host()?;
  if let Some(port) = url.port() {
    Some(format!("{}:{}", host, port))
  } else {
    match url.scheme() {
      "https" => Some(format!("{}:443", host)),
      "http" => Some(format!("{}:80", host)),
      _ => None,
    }
  }
}

// DO NOT make this public. People should use `cli_options.permissions_options/permissions_options_for_dir`
fn flags_to_permissions_options(
  flags: &PermissionFlags,
  mut config: Option<&PermissionsObjectWithBase>,
) -> Result<PermissionsOptions, AnyError> {
  fn handle_allow(
    allow_all_flag: bool,
    allow_all_config: Option<bool>,
    value: Option<&Vec<String>>,
    config: Option<&PermissionConfigValue>,
    parse_config_value: &impl Fn(&str) -> String,
  ) -> Option<Vec<String>> {
    if allow_all_flag {
      Some(vec![])
    } else if let Some(value) = value {
      Some(value.clone())
    } else if let Some(config) = config {
      match config {
        PermissionConfigValue::All => Some(vec![]),
        PermissionConfigValue::Some(items) => {
          if items.is_empty() {
            None
          } else {
            Some(
              items
                .iter()
                .map(|value| parse_config_value(value))
                .collect(),
            )
          }
        }
        PermissionConfigValue::None => None,
      }
    } else if allow_all_config == Some(true) {
      Some(vec![])
    } else {
      None
    }
  }

  fn handle_deny_or_ignore(
    value: Option<&Vec<String>>,
    config: Option<&PermissionConfigValue>,
    parse_config_value: &impl Fn(&str) -> String,
  ) -> Option<Vec<String>> {
    if let Some(value) = value {
      Some(value.clone())
    } else if let Some(config) = config {
      match config {
        PermissionConfigValue::All => Some(vec![]),
        PermissionConfigValue::Some(items) => Some(
          items
            .iter()
            .map(|value| parse_config_value(value))
            .collect(),
        ),
        PermissionConfigValue::None => None,
      }
    } else {
      None
    }
  }

  if flags.allow_all {
    config = None;
  }

  let config_dir = match &config {
    Some(config) => {
      let mut path = deno_path_util::url_to_file_path(&config.base)?;
      path.pop();
      Some(path)
    }
    None => None,
  };

  let make_fs_config_value_absolute = |value: &str| match &config_dir {
    Some(dir_path) => {
      PathDescriptor::new_known_cwd(Cow::Borrowed(Path::new(value)), dir_path)
        .into_path_buf()
        .into_os_string()
        .into_string()
        .unwrap()
    }
    None => value.to_string(),
  };
  let make_run_config_value_absolute = |value: &str| match &config_dir {
    Some(dir_path) => {
      if AllowRunDescriptor::is_path(value) {
        PathDescriptor::new_known_cwd(Cow::Borrowed(Path::new(value)), dir_path)
          .into_path_buf()
          .into_os_string()
          .into_string()
          .unwrap()
      } else {
        value.to_string()
      }
    }
    None => value.to_string(),
  };
  let identity = |value: &str| value.to_string();

  Ok(PermissionsOptions {
    allow_env: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_env.as_ref(),
      config.and_then(|c| c.permissions.env.allow.as_ref()),
      &identity,
    ),
    deny_env: handle_deny_or_ignore(
      flags.deny_env.as_ref(),
      config.and_then(|c| c.permissions.env.deny.as_ref()),
      &identity,
    ),
    ignore_env: handle_deny_or_ignore(
      flags.ignore_env.as_ref(),
      config.and_then(|c| c.permissions.env.ignore.as_ref()),
      &identity,
    ),
    allow_net: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_net.as_ref(),
      config.and_then(|c| c.permissions.net.allow.as_ref()),
      &identity,
    ),
    deny_net: handle_deny_or_ignore(
      flags.deny_net.as_ref(),
      config.and_then(|c| c.permissions.net.deny.as_ref()),
      &identity,
    ),
    allow_ffi: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_ffi.as_ref(),
      config.and_then(|c| c.permissions.ffi.allow.as_ref()),
      &make_fs_config_value_absolute,
    ),
    deny_ffi: handle_deny_or_ignore(
      flags.deny_ffi.as_ref(),
      config.and_then(|c| c.permissions.ffi.deny.as_ref()),
      &make_fs_config_value_absolute,
    ),
    allow_read: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_read.as_ref(),
      config.and_then(|c| c.permissions.read.allow.as_ref()),
      &make_fs_config_value_absolute,
    ),
    deny_read: handle_deny_or_ignore(
      flags.deny_read.as_ref(),
      config.and_then(|c| c.permissions.read.deny.as_ref()),
      &make_fs_config_value_absolute,
    ),
    ignore_read: handle_deny_or_ignore(
      flags.ignore_read.as_ref(),
      config.and_then(|c| c.permissions.read.ignore.as_ref()),
      &make_fs_config_value_absolute,
    ),
    allow_run: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_run.as_ref(),
      config.and_then(|c| c.permissions.run.allow.as_ref()),
      &make_run_config_value_absolute,
    ),
    deny_run: handle_deny_or_ignore(
      flags.deny_run.as_ref(),
      config.and_then(|c| c.permissions.run.deny.as_ref()),
      &make_run_config_value_absolute,
    ),
    allow_sys: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_sys.as_ref(),
      config.and_then(|c| c.permissions.sys.allow.as_ref()),
      &identity,
    ),
    deny_sys: handle_deny_or_ignore(
      flags.deny_sys.as_ref(),
      config.and_then(|c| c.permissions.sys.deny.as_ref()),
      &identity,
    ),
    allow_write: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_write.as_ref(),
      config.and_then(|c| c.permissions.write.allow.as_ref()),
      &make_fs_config_value_absolute,
    ),
    deny_write: handle_deny_or_ignore(
      flags.deny_write.as_ref(),
      config.and_then(|c| c.permissions.write.deny.as_ref()),
      &make_fs_config_value_absolute,
    ),
    allow_import: handle_allow(
      flags.allow_all,
      config.and_then(|c| c.permissions.all),
      flags.allow_import.as_ref(),
      config.and_then(|c| c.permissions.import.allow.as_ref()),
      &identity,
    ),
    deny_import: handle_deny_or_ignore(
      flags.deny_import.as_ref(),
      config.and_then(|c| c.permissions.import.deny.as_ref()),
      &identity,
    ),
    prompt: !resolve_no_prompt(flags),
  })
}

/// The permissions an app grants an extension in ende.json
/// (`extensions["@scope/name"].permissions`), with relative paths resolved
/// against the config file. Never prompts.
/// The running executable (with symlinks resolved), and the `.git` of the
/// repository holding `root` (the first one up from it, and the folder a
/// `.git` file points at), which no sandbox or extension may write.
#[allow(clippy::disallowed_methods, reason = "finding what Ende must protect")]
pub fn executable_and_repository_paths(root: &Path) -> Vec<PathBuf> {
  let mut paths = Vec::new();
  if let Ok(exe) = std::env::current_exe() {
    paths.push(std::fs::canonicalize(&exe).unwrap_or(exe));
  }
  for dir in root.ancestors() {
    let git = dir.join(".git");
    if let Ok(metadata) = std::fs::symlink_metadata(&git) {
      if metadata.is_file()
        && let Ok(text) = std::fs::read_to_string(&git)
        && let Some(target) = text.trim().strip_prefix("gitdir:")
      {
        paths.push(dir.join(target.trim()));
      }
      paths.push(git);
      break;
    }
  }
  paths
}

pub fn extension_grant_permissions_options(
  grant: &ExtensionPermissions,
) -> Result<PermissionsOptions, AnyError> {
  let mut options = match grant {
    ExtensionPermissions::Object(object) => {
      flags_to_permissions_options(&PermissionFlags::default(), Some(object))?
    }
    ExtensionPermissions::Names(names) => permission_names_to_options(names),
  };
  options.prompt = false;
  Ok(options)
}

/// Options granting each named permission whole (`["read", "net"]`); `all`
/// names every permission. Never prompts.
pub fn permission_names_to_options(names: &[String]) -> PermissionsOptions {
  let has = |name: &str| names.iter().any(|n| n == name || n == "all");
  let whole = |name: &str| has(name).then(Vec::new);
  PermissionsOptions {
    allow_env: whole("env"),
    allow_net: whole("net"),
    allow_ffi: whole("ffi"),
    allow_read: whole("read"),
    allow_run: whole("run"),
    allow_sys: whole("sys"),
    allow_write: whole("write"),
    allow_import: whole("import"),
    prompt: false,
    ..Default::default()
  }
}

/// (Ende only.) Errors on a `sidecar:<name>` run entry in a deny list, where
/// it means nothing. Outside a desktop build, also drops those in the allow
/// list, where only the app `ende desktop` builds can resolve them, and
/// returns them. A desktop app replaces its own with the sidecar's path when
/// it starts.
fn drop_sidecar_grants(
  options: PermissionsOptions,
  desktop_build: bool,
) -> Result<(PermissionsOptions, Vec<String>), AnyError> {
  if let Some(entry) = options
    .deny_run
    .iter()
    .flatten()
    .find(|entry| sidecar_grant_name(entry).is_some())
  {
    bail!(
      "\"{entry}\" can't be denied: \"{SIDECAR_GRANT_PREFIX}\" only grants \
       a desktop app's sidecar. Leave it out of the run permission to deny it"
    );
  }
  if desktop_build {
    return Ok((options, Vec::new()));
  }
  let dropped = options
    .allow_run
    .iter()
    .flatten()
    .filter(|entry| sidecar_grant_name(entry).is_some())
    .cloned()
    .collect();
  Ok((without_sidecar_grants(options), dropped))
}

/// (Ende only.) The warning for `sidecar:<name>` run entries dropped outside
/// a desktop build.
fn sidecar_grants_ignored_message(dropped: &[String]) -> String {
  format!(
    "Ignoring the run permission{} {}: only apps built with `ende desktop` \
     have sidecars",
    if dropped.len() == 1 { "" } else { "s" },
    dropped
      .iter()
      .map(|entry| format!("\"{entry}\""))
      .collect::<Vec<_>>()
      .join(", ")
  )
}

/// (Ende only.) `options` without its `sidecar:<name>` run entries, for the
/// permissions a desktop build itself runs with: only the app it builds can
/// resolve them. A list left empty grants nothing, rather than everything.
pub fn without_sidecar_grants(
  mut options: PermissionsOptions,
) -> PermissionsOptions {
  if let Some(allow_run) = &mut options.allow_run
    && !allow_run.is_empty()
  {
    allow_run.retain(|entry| sidecar_grant_name(entry).is_none());
    if allow_run.is_empty() {
      options.allow_run = None;
    }
  }
  options
}

fn augment_permissions_with_serve_flags(
  permissions_options: &mut PermissionsOptions,
  serve_flags: &ServeFlags,
) -> Result<(), AnyError> {
  let allowed = flags_net::parse(vec![if serve_flags.host == "0.0.0.0" {
    format!(":{}", serve_flags.port)
  } else {
    format!("{}:{}", serve_flags.host, serve_flags.port)
  }])?;
  match &mut permissions_options.allow_net {
    None => {
      permissions_options.allow_net = Some(allowed);
    }
    Some(v) => {
      if !v.is_empty() {
        v.extend(allowed);
      }
    }
  }
  Ok(())
}

#[cfg(test)]
mod test {
  #[test]
  fn sidecar_grants_are_dropped_outside_desktop_builds() {
    use ende_runtime::ende_permissions::PermissionsOptions;

    let svec = |v: &[&str]| v.iter().map(ToString::to_string).collect();
    let allow = |list: &[&str]| PermissionsOptions {
      allow_run: Some(svec(list)),
      ..Default::default()
    };
    let both = allow(&["curl", "sidecar:ffmpeg"]);
    // A desktop build keeps them for the app it builds.
    assert_eq!(
      super::drop_sidecar_grants(both.clone(), true).unwrap(),
      (both.clone(), vec![])
    );
    assert_eq!(
      super::drop_sidecar_grants(both, false).unwrap(),
      (allow(&["curl"]), svec(&["sidecar:ffmpeg"]))
    );
    // A list left empty grants nothing, rather than everything.
    let (options, dropped) =
      super::drop_sidecar_grants(allow(&["sidecar:ffmpeg"]), false).unwrap();
    assert_eq!(options.allow_run, None);
    assert_eq!(dropped, svec(&["sidecar:ffmpeg"]));

    let deny = PermissionsOptions {
      deny_run: Some(svec(&["sidecar:ffmpeg"])),
      ..Default::default()
    };
    for desktop_build in [true, false] {
      assert_eq!(
        super::drop_sidecar_grants(deny.clone(), desktop_build)
          .unwrap_err()
          .to_string(),
        "\"sidecar:ffmpeg\" can't be denied: \"sidecar:\" only grants a \
         desktop app's sidecar. Leave it out of the run permission to deny it"
      );
    }
  }

  #[test]
  fn sidecar_grant_warning_names_the_entries() {
    let svec =
      |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(
      super::sidecar_grants_ignored_message(&svec(&["sidecar:ffmpeg"])),
      "Ignoring the run permission \"sidecar:ffmpeg\": only apps built with \
       `ende desktop` have sidecars"
    );
    assert_eq!(
      super::sidecar_grants_ignored_message(&svec(&["sidecar:a", "sidecar:b"])),
      "Ignoring the run permissions \"sidecar:a\", \"sidecar:b\": only apps \
       built with `ende desktop` have sidecars"
    );
  }

  #[test]
  fn desktop_builds_run_without_sidecar_grants() {
    use ende_runtime::ende_permissions::PermissionsOptions;

    let svec = |v: &[&str]| Some(v.iter().map(ToString::to_string).collect());
    let allow_run = |list| {
      super::without_sidecar_grants(PermissionsOptions {
        allow_run: list,
        ..Default::default()
      })
      .allow_run
    };
    assert_eq!(
      allow_run(svec(&["curl", "sidecar:ffmpeg"])),
      svec(&["curl"])
    );
    // Only sidecars: nothing left to run, not everything.
    assert_eq!(allow_run(svec(&["sidecar:ffmpeg"])), None);
    assert_eq!(allow_run(svec(&[])), svec(&[]));
    assert_eq!(allow_run(None), None);
  }

  #[test]
  fn http_timeout_env_is_whole_seconds() {
    assert_eq!(super::parse_http_timeout_env("0").unwrap(), 0);
    assert_eq!(super::parse_http_timeout_env(" 45 ").unwrap(), 45);
    for bad in ["", "soon", "-1", "1.5"] {
      let err = super::parse_http_timeout_env(bad).unwrap_err();
      assert_eq!(
        err.to_string(),
        format!(
          "ENDE_HTTP_TIMEOUT must be a number of seconds (0 for no timeout), not \"{bad}\""
        )
      );
    }
  }

  #[test]
  #[allow(clippy::disallowed_methods, reason = "test fixtures on disk")]
  fn the_executable_and_the_repository_are_protected() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(repo.join(".git").join("hooks")).unwrap();
    let root = repo.join("app").join("sub");
    std::fs::create_dir_all(&root).unwrap();
    let paths = executable_and_repository_paths(&root);
    let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
    assert!(paths.contains(&exe), "{paths:?}");
    assert!(paths.contains(&repo.join(".git")), "{paths:?}");
    // A worktree's `.git` file points at the real folder.
    let worktree = repo.join("worktree");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(worktree.join(".git"), "gitdir: ../.git/worktrees/w\n")
      .unwrap();
    let paths = executable_and_repository_paths(&worktree);
    assert!(paths.contains(&worktree.join(".git")), "{paths:?}");
    assert!(
      paths.contains(&worktree.join("../.git/worktrees/w")),
      "{paths:?}"
    );
  }

  use ende_config::ende_json::AllowDenyIgnorePermissionConfig;
  use ende_config::ende_json::AllowDenyPermissionConfig;
  use ende_config::ende_json::PermissionsObject;
  use pretty_assertions::assert_eq;

  use super::*;
  use crate::util::env::resolve_cwd;

  #[test]
  fn resolve_import_map_flags_take_precedence() {
    let config_text = r#"{
      "importMap": "import_map.json"
    }"#;
    let cwd = &resolve_cwd(None).unwrap();
    let config_specifier = Url::parse("file:///deno/ende.jsonc").unwrap();
    let config_file = ConfigFile::new(config_text, config_specifier).unwrap();
    let actual = resolve_import_map_specifier(
      Some("import-map.json"),
      Some(&config_file),
      cwd,
    );
    let import_map_path = cwd.join("import-map.json");
    let expected_specifier =
      deno_path_util::url_from_file_path(&import_map_path).unwrap();
    assert!(actual.is_ok());
    let actual = actual.unwrap();
    assert_eq!(actual, Some(expected_specifier));
  }

  #[test]
  fn resolve_import_map_none() {
    let config_text = r#"{}"#;
    let config_specifier = Url::parse("file:///deno/ende.jsonc").unwrap();
    let config_file = ConfigFile::new(config_text, config_specifier).unwrap();
    let actual =
      resolve_import_map_specifier(None, Some(&config_file), Path::new("/"));
    assert!(actual.is_ok());
    let actual = actual.unwrap();
    assert_eq!(actual, None);
  }

  #[test]
  fn resolve_import_map_no_config() {
    let actual = resolve_import_map_specifier(None, None, Path::new("/"));
    assert!(actual.is_ok());
    let actual = actual.unwrap();
    assert_eq!(actual, None);
  }

  #[test]
  fn jsr_urls() {
    let reg_url = jsr_url();
    assert!(reg_url.as_str().ends_with('/'));
    let reg_api_url = jsr_api_url();
    assert!(reg_api_url.as_str().ends_with('/'));
  }

  #[test]
  fn test_allow_import_host_from_url() {
    fn parse(text: &str) -> Option<String> {
      allow_import_host_from_url(&Url::parse(text).unwrap())
    }

    assert_eq!(
      parse("http://127.0.0.1:4250"),
      Some("127.0.0.1:4250".to_string())
    );
    assert_eq!(parse("http://jsr.io"), Some("jsr.io:80".to_string()));
    assert_eq!(
      parse("https://example.com"),
      Some("example.com:443".to_string())
    );
    assert_eq!(
      parse("http://example.com"),
      Some("example.com:80".to_string())
    );
    assert_eq!(parse("file:///example.com"), None);
  }

  #[test]
  fn permission_names_to_options_grants_whole_permissions() {
    let names = |names: &[&str]| {
      permission_names_to_options(
        &names.iter().map(ToString::to_string).collect::<Vec<_>>(),
      )
    };
    assert_eq!(names(&[]), PermissionsOptions::default());
    assert_eq!(
      names(&["read", "net"]),
      PermissionsOptions {
        allow_read: Some(vec![]),
        allow_net: Some(vec![]),
        ..Default::default()
      }
    );
    assert_eq!(
      names(&["all"]),
      PermissionsOptions {
        allow_env: Some(vec![]),
        allow_net: Some(vec![]),
        allow_ffi: Some(vec![]),
        allow_read: Some(vec![]),
        allow_run: Some(vec![]),
        allow_sys: Some(vec![]),
        allow_write: Some(vec![]),
        allow_import: Some(vec![]),
        ..Default::default()
      }
    );
  }

  #[test]
  fn extension_grant_permissions_options_resolves_against_the_config() {
    let base_dir = resolve_cwd(None).unwrap().join("sub");
    let grant =
      ExtensionPermissions::Object(Box::new(PermissionsObjectWithBase {
        base: deno_path_util::url_from_file_path(&base_dir.join("ende.json"))
          .unwrap(),
        permissions: PermissionsObject {
          read: AllowDenyIgnorePermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "./data".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "./data/secret".to_string(),
            ])),
            ignore: None,
          },
          net: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::All),
            deny: None,
          },
          ..Default::default()
        },
      }));
    let options = extension_grant_permissions_options(&grant).unwrap();
    assert_eq!(
      options,
      PermissionsOptions {
        allow_read: Some(vec![
          base_dir.join("data").to_string_lossy().into_owned()
        ]),
        deny_read: Some(vec![
          // Joined per component: "data/secret" would keep its forward
          // slash on Windows, while the grant resolves to `data\secret`.
          base_dir
            .join("data")
            .join("secret")
            .to_string_lossy()
            .into_owned()
        ]),
        allow_net: Some(vec![]),
        prompt: false,
        ..Default::default()
      }
    );
    let options =
      extension_grant_permissions_options(&ExtensionPermissions::Names(vec![
        "env".to_string(),
      ]))
      .unwrap();
    assert_eq!(
      options,
      PermissionsOptions {
        allow_env: Some(vec![]),
        prompt: false,
        ..Default::default()
      }
    );
  }

  #[test]
  fn test_flags_to_permission_options() {
    let base_dir = resolve_cwd(None).unwrap().join("sub");
    {
      let flags = PermissionFlags::default();
      let config = PermissionsObjectWithBase {
        base: deno_path_util::url_from_file_path(&base_dir.join("ende.json"))
          .unwrap(),
        permissions: PermissionsObject {
          all: None,
          read: AllowDenyIgnorePermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              ".".to_string(),
              "./read-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "./read-deny".to_string(),
            ])),
            ignore: Some(PermissionConfigValue::Some(vec![
              "./read-ignore".to_string(),
            ])),
          },
          write: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "./write-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "./write-deny".to_string(),
            ])),
          },
          import: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "jsr.io".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "example.com".to_string(),
            ])),
          },
          env: AllowDenyIgnorePermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "env-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "env-deny".to_string(),
            ])),
            ignore: Some(PermissionConfigValue::Some(vec![
              "env-ignore".to_string(),
            ])),
          },
          net: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "net-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "net-deny".to_string(),
            ])),
          },
          run: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "run-allow".to_string(),
              "./relative-run-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "run-deny".to_string(),
              "./relative-run-deny".to_string(),
            ])),
          },
          ffi: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "./ffi-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "./ffi-deny".to_string(),
            ])),
          },
          sys: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "sys-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "sys-deny".to_string(),
            ])),
          },
        },
      };
      let permissions_options =
        flags_to_permissions_options(&flags, Some(&config)).unwrap();
      assert_eq!(
        permissions_options,
        PermissionsOptions {
          allow_env: Some(vec!["env-allow".to_string()]),
          deny_env: Some(vec!["env-deny".to_string()]),
          ignore_env: Some(vec!["env-ignore".to_string()]),
          allow_net: Some(vec!["net-allow".to_string()]),
          deny_net: Some(vec!["net-deny".to_string()]),
          allow_ffi: Some(vec![
            base_dir
              .join("ffi-allow")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          deny_ffi: Some(vec![
            base_dir
              .join("ffi-deny")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          allow_read: Some(vec![
            base_dir.clone().into_os_string().into_string().unwrap(),
            base_dir
              .join("read-allow")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          deny_read: Some(vec![
            base_dir
              .join("read-deny")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          ignore_read: Some(vec![
            base_dir
              .join("read-ignore")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          allow_run: Some(vec![
            "run-allow".to_string(),
            base_dir
              .join("relative-run-allow")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          deny_run: Some(vec![
            "run-deny".to_string(),
            base_dir
              .join("relative-run-deny")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          allow_sys: Some(vec!["sys-allow".to_string()]),
          deny_sys: Some(vec!["sys-deny".to_string()]),
          allow_write: Some(vec![
            base_dir
              .join("write-allow")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          deny_write: Some(vec![
            base_dir
              .join("write-deny")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          allow_import: Some(vec!["jsr.io".to_string()]),
          deny_import: Some(vec!["example.com".to_string()]),
          prompt: true
        }
      );
    }
    {
      let flags = PermissionFlags {
        allow_read: Some(vec!["./folder".to_string()]),
        ..Default::default()
      };
      let config = PermissionsObjectWithBase {
        base: deno_path_util::url_from_file_path(&base_dir.join("ende.json"))
          .unwrap(),
        permissions: PermissionsObject {
          // will use all permissions except for the explicitly specified permissions
          // and the explicit flag will replace
          all: Some(true),
          write: AllowDenyPermissionConfig {
            allow: Some(PermissionConfigValue::Some(vec![
              "./write-allow".to_string(),
            ])),
            deny: Some(PermissionConfigValue::Some(vec![
              "./write-deny".to_string(),
            ])),
          },
          ..Default::default()
        },
      };
      let permissions_options =
        flags_to_permissions_options(&flags, Some(&config)).unwrap();
      assert_eq!(
        permissions_options,
        PermissionsOptions {
          allow_env: Some(vec![]),
          deny_env: None,
          ignore_env: None,
          allow_net: Some(vec![]),
          deny_net: None,
          allow_ffi: Some(vec![]),
          deny_ffi: None,
          allow_read: Some(vec!["./folder".to_string()]),
          deny_read: None,
          ignore_read: None,
          allow_run: Some(vec![]),
          deny_run: None,
          allow_sys: Some(vec![]),
          deny_sys: None,
          allow_write: Some(vec![
            base_dir
              .join("write-allow")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          deny_write: Some(vec![
            base_dir
              .join("write-deny")
              .into_os_string()
              .into_string()
              .unwrap()
          ]),
          allow_import: Some(vec![]),
          deny_import: None,
          prompt: true
        }
      );
    }
  }
}
