// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::cell::Cell;
use std::env;
use std::ffi::OsString;
use std::fs::File;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use capacity_builder::BytesAppendable;
use deno_ast::MediaType;
use deno_ast::ModuleKind;
use deno_ast::ModuleSpecifier;
use deno_graph::ModuleGraph;
use deno_path_util::fs::atomic_write_file_with_retries;
use deno_path_util::url_from_directory_path;
use deno_path_util::url_to_file_path;
use ende_cache_dir::CACHE_PERM;
use ende_core::anyhow::Context;
use ende_core::anyhow::bail;
use ende_core::error::AnyError;
use ende_core::serde_json;
use ende_core::url::Url;
use ende_lib::args::CaData;
use ende_lib::args::UnstableConfig;
use ende_lib::standalone::binary::DesktopBundleMetadata;
use ende_lib::standalone::binary::InitialWindowConfig;
use ende_lib::standalone::binary::MAGIC_BYTES;
use ende_lib::standalone::binary::Metadata;
use ende_lib::standalone::binary::RemoteModuleEntry;
use ende_lib::standalone::binary::SerializedResolverWorkspaceJsrPackage;
use ende_lib::standalone::binary::SerializedWorkspaceResolver;
use ende_lib::standalone::binary::SerializedWorkspaceResolverImportMap;
use ende_lib::standalone::binary::SpecifierDataStore;
use ende_lib::standalone::binary::SpecifierId;
use ende_lib::standalone::virtual_fs::BuiltVfs;
use ende_lib::standalone::virtual_fs::VfsBuilder;
use ende_lib::standalone::virtual_fs::WindowsSystemRootablePath;
use ende_lib::util::hash::FastInsecureHasher;
use ende_lib::util::text_encoding::is_valid_utf8;
use ende_lib::util::v8::construct_v8_flags;
use ende_lib::version::ENDE_VERSION_INFO;
use ende_resolver::file_fetcher::FetchLocalOptions;
use ende_resolver::file_fetcher::FetchOptions;
use ende_resolver::file_fetcher::FetchPermissionsOptionRef;
use ende_resolver::workspace::WorkspaceResolver;
use indexmap::IndexMap;

use super::runtime_sums::RELEASE_TARGETS;
use super::virtual_fs::output_vfs;
use crate::args::CliOptions;
use crate::args::CompileFlags;
use crate::args::JavaScriptEngine;
use crate::args::get_default_v8_flags;
use crate::args::resolve_compile_target;
use crate::cache::EndeDir;
use crate::file_fetcher::CliFileFetcher;
use crate::http_util::HttpClientProvider;
use crate::module_loader::CliEmitter;
use crate::sys::CliSys;
use crate::util::archive;
use crate::util::env::handle_dotenv_error;
use crate::util::env::handle_dotenv_io_error;
use crate::util::env::handle_dotenv_not_found;
use crate::util::progress_bar::ProgressBar;
use crate::util::progress_bar::ProgressBarStyle;
use crate::util::progress_bar::ProgressMessagePrompt;
use crate::util::sha256sum::parse_sha256sum;

/// A URL that can be designated as the base for relative URLs.
///
/// After creation, this URL may be used to get the key for a
/// module in the binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StandaloneRelativeFileBaseUrl<'a> {
  WindowsSystemRoot,
  Path(&'a Url),
}

impl StandaloneRelativeFileBaseUrl<'_> {
  /// Gets the module map key of the provided specifier.
  ///
  /// * Descendant file specifiers will be made relative to the base.
  /// * Non-descendant file specifiers will stay as-is (absolute).
  /// * Non-file specifiers will stay as-is.
  pub fn specifier_key<'b>(&self, target: &'b Url) -> Cow<'b, str> {
    if target.scheme() != "file" {
      return Cow::Borrowed(target.as_str());
    }
    let base = match self {
      Self::Path(base) => base,
      Self::WindowsSystemRoot => return Cow::Borrowed(target.path()),
    };

    match base.make_relative(target) {
      Some(relative) => {
        // This is not a great scenario to have because it means that the
        // specifier is outside the vfs and could cause the binary to act
        // strangely. If you encounter this, the fix is to add more paths
        // to the vfs builder by calling `add_possible_min_root_dir`.
        debug_assert!(
          !relative.starts_with("../"),
          "{} -> {} ({})",
          base.as_str(),
          target.as_str(),
          relative,
        );
        Cow::Owned(relative)
      }
      None => Cow::Borrowed(target.as_str()),
    }
  }
}

struct SpecifierStore<'a> {
  data: IndexMap<&'a Url, SpecifierId>,
}

impl<'a> SpecifierStore<'a> {
  pub fn with_capacity(capacity: usize) -> Self {
    Self {
      data: IndexMap::with_capacity(capacity),
    }
  }

  pub fn get_or_add(&mut self, specifier: &'a Url) -> SpecifierId {
    let len = self.data.len();
    let entry = self.data.entry(specifier);
    match entry {
      indexmap::map::Entry::Occupied(occupied_entry) => *occupied_entry.get(),
      indexmap::map::Entry::Vacant(vacant_entry) => {
        let new_id = SpecifierId::new(len as u32);
        vacant_entry.insert(new_id);
        new_id
      }
    }
  }

  pub fn for_serialization(
    self,
    base_url: &StandaloneRelativeFileBaseUrl<'a>,
  ) -> SpecifierStoreForSerialization<'a> {
    SpecifierStoreForSerialization {
      data: self
        .data
        .into_iter()
        .map(|(specifier, id)| (base_url.specifier_key(specifier), id))
        .collect(),
    }
  }
}

struct SpecifierStoreForSerialization<'a> {
  data: Vec<(Cow<'a, str>, SpecifierId)>,
}

impl<'a> BytesAppendable<'a> for &'a SpecifierStoreForSerialization<'a> {
  fn append_to_builder<TBytes: capacity_builder::BytesType>(
    self,
    builder: &mut capacity_builder::BytesBuilder<'a, TBytes>,
  ) {
    builder.append_le(self.data.len() as u32);
    for (specifier_str, id) in &self.data {
      builder.append_le(specifier_str.len() as u32);
      builder.append(specifier_str.as_ref());
      builder.append(*id);
    }
  }
}

pub fn is_standalone_binary(exe_path: &Path) -> bool {
  let Ok(data) = std::fs::read(exe_path) else {
    return false;
  };
  libsui::utils::is_elf(&data)
    || libsui::utils::is_pe(&data)
    || libsui::utils::is_macho(&data)
}

/// Validate a user-provided `--app-name`. The name becomes a single directory
/// component under the platform's app data directory at runtime. Because a
/// binary can be cross-compiled, validate against the union of what every
/// target OS allows so the baked identity resolves to one unambiguous
/// directory component everywhere, rather than escaping the directory or
/// failing on the target's filesystem. Done here so the user gets a clear
/// compile-time error instead of a surprising (or unusable) store location.
fn validate_app_name(app_name: &str) -> Result<(), AnyError> {
  const RESERVED_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6",
    "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6",
    "lpt7", "lpt8", "lpt9",
  ];

  // Windows reserved device names match case-insensitively against the portion
  // before the first `.` (so `nul`, `NUL`, and `nul.txt` all match).
  let stem = app_name.split('.').next().unwrap_or(app_name);
  let is_reserved_name =
    RESERVED_NAMES.iter().any(|n| stem.eq_ignore_ascii_case(n));

  let reason = if app_name.is_empty() {
    Some("must not be empty")
  } else if app_name == "." || app_name == ".." {
    Some("must not be `.` or `..`")
  } else if app_name
    // `/` and `\` are path separators; `<>:"|?*` are reserved on Windows;
    // control characters are rejected by the filesystem.
    .contains(|c: char| {
      matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
        || c.is_control()
    })
  {
    Some("must not contain path separators or any of `<>:\"|?*`")
  } else if app_name.ends_with('.')
    || app_name.ends_with(' ')
    || app_name.starts_with(' ')
  {
    // Windows silently strips trailing dots and spaces, which would change the
    // identity out from under the user; a leading space is an error-prone
    // directory name everywhere, so reject it too.
    Some("must not start or end with a space, or end with a `.`")
  } else if is_reserved_name {
    Some("must not be a reserved device name (e.g. `CON`, `NUL`, `COM1`)")
  } else {
    None
  };

  if let Some(reason) = reason {
    bail!("Invalid `--app-name` value {:?}: {}.", app_name, reason);
  }
  Ok(())
}

fn default_app_name(display_output_filename: &str, is_desktop: bool) -> String {
  if is_desktop {
    // A desktop build's compile output is an intermediate shared library. The
    // final app is packaged without this platform-specific extension, so keep
    // its baked identity (and default window title) in sync with that name.
    Path::new(display_output_filename)
      .file_stem()
      .and_then(|stem| stem.to_str())
      .unwrap_or(display_output_filename)
      .to_string()
  } else {
    display_output_filename
      .strip_suffix(".exe")
      .unwrap_or(display_output_filename)
      .to_string()
  }
}

/// Resolve the stable app identity baked into a compiled binary: an explicit
/// `--app-name`, otherwise the output file name (minus the executable extension
/// added by Ende). The derived default is held to the same rules as an explicit
/// flag, since it becomes a single directory component at runtime (possibly on
/// a different target OS when cross-compiling); otherwise an output name like
/// `aux` or one with a trailing dot would silently break persistent storage on
/// the target.
fn resolve_app_name(
  compile_flags: &CompileFlags,
  display_output_filename: &str,
  is_desktop: bool,
) -> Result<String, AnyError> {
  let app_name = compile_flags
    .app_name
    .clone()
    .unwrap_or_else(|| default_app_name(display_output_filename, is_desktop));
  validate_app_name(&app_name)?;
  Ok(app_name)
}

/// See [`EndeCompileBinaryWriter::resolve_desktop_identity`].
#[derive(Default)]
struct DesktopIdentity {
  app_identifier: Option<String>,
  app_origin_host: Option<String>,
}

pub struct WriteBinOptions<'a> {
  pub writer: File,
  pub display_output_filename: &'a str,
  pub graph: &'a ModuleGraph,
  pub entrypoint: &'a ModuleSpecifier,
  pub include_paths: &'a [ModuleSpecifier],
  pub exclude_paths: Vec<PathBuf>,
  pub compile_flags: &'a CompileFlags,
  /// (Ende only.) Set for a desktop app.
  pub desktop_bundle: Option<&'a DesktopBundleMetadata>,
}

pub struct EndeCompileBinaryWriter<'a> {
  cli_options: &'a CliOptions,
  ende_dir: &'a EndeDir,
  emitter: &'a CliEmitter,
  file_fetcher: &'a CliFileFetcher,
  http_client_provider: &'a HttpClientProvider,
  workspace_resolver: &'a WorkspaceResolver<CliSys>,
  is_desktop: bool,
}

impl<'a> EndeCompileBinaryWriter<'a> {
  pub fn new(
    cli_options: &'a CliOptions,
    ende_dir: &'a EndeDir,
    emitter: &'a CliEmitter,
    file_fetcher: &'a CliFileFetcher,
    http_client_provider: &'a HttpClientProvider,
    workspace_resolver: &'a WorkspaceResolver<CliSys>,
    is_desktop: bool,
  ) -> Self {
    Self {
      cli_options,
      ende_dir,
      emitter,
      file_fetcher,
      http_client_provider,
      workspace_resolver,
      is_desktop,
    }
  }

  pub async fn write_bin(
    &self,
    options: WriteBinOptions<'_>,
  ) -> Result<(), AnyError> {
    // Resolve a desktop app's identity first, so an identifier that can't be
    // the app's origin host fails before the base binary is fetched.
    let desktop_identity = self.resolve_desktop_identity(
      options.compile_flags,
      options.display_output_filename,
    )?;
    // Select base binary based on target
    let mut original_binary =
      self.get_base_binary(options.compile_flags).await?;

    if options.compile_flags.no_terminal {
      let target = resolve_compile_target(options.compile_flags);
      if !target.contains("windows") {
        bail!(
          "The `--no-terminal` flag is only available when targeting Windows (current: {})",
          target,
        )
      }
      set_windows_binary_to_gui(&mut original_binary)
        .context("Setting windows binary to GUI.")?;
    }
    if options.compile_flags.icon.is_some() {
      let target = resolve_compile_target(options.compile_flags);
      // Desktop builds handle icons during app bundle packaging.
      if !target.contains("windows") && !self.is_desktop {
        bail!(
          "The `--icon` flag is only available when targeting Windows (current: {})",
          target,
        );
      }
    }
    // Validate the resolved app name (explicit `--app-name` or the default
    // derived from the output file name) up front, so an invalid name fails
    // before we do any work to write the binary. The returned name is discarded
    // here; the value actually baked into the metadata is resolved again at the
    // write site below.
    resolve_app_name(
      options.compile_flags,
      options.display_output_filename,
      self.is_desktop,
    )?;
    self
      .write_standalone_binary(options, original_binary, desktop_identity)
      .await
  }

  /// The identifier and origin host a desktop build bakes into its metadata.
  /// Empty for other builds.
  fn resolve_desktop_identity(
    &self,
    compile_flags: &CompileFlags,
    display_output_filename: &str,
  ) -> Result<DesktopIdentity, AnyError> {
    if !self.is_desktop {
      return Ok(DesktopIdentity::default());
    }
    let app_name =
      resolve_app_name(compile_flags, display_output_filename, true)?;
    let configured = self
      .cli_options
      .start_dir
      .to_desktop_config()
      .ok()
      .and_then(|c| c.app.as_ref()?.identifier.clone());
    let app_identifier = crate::tools::desktop::baked_app_identifier(
      configured.as_deref(),
      &app_name,
    );
    if configured.is_none()
      && let Some(id) = &app_identifier
    {
      log::warn!(
        "ende.json `desktop.app.identifier` is not set; using {id:?}, derived from the app name.\n\
         Renaming the app changes it, and the app loses its storage."
      );
    }
    let app_origin_host = app_identifier
      .as_deref()
      .map(|id| {
        crate::tools::desktop::baked_app_origin_host(configured.as_deref(), id)
      })
      .transpose()?;
    Ok(DesktopIdentity {
      app_identifier,
      app_origin_host,
    })
  }

  async fn get_base_binary(
    &self,
    compile_flags: &CompileFlags,
  ) -> Result<Vec<u8>, AnyError> {
    if self.is_desktop {
      return self.get_desktop_base_binary(compile_flags).await;
    }

    // Used for testing.
    //
    // Phase 2 of the 'min sized' ende compile RFC talks
    // about adding this as a flag.
    if let Some(path) = get_dev_binary_path() {
      if compile_flags.engine == JavaScriptEngine::QuickJs {
        log::warn!(
          "--engine quickjs is ignored when using the development endert at {}",
          path.to_string_lossy()
        );
      }
      log::debug!("Resolved endert: {}", path.to_string_lossy());
      return std::fs::read(&path).with_context(|| {
        format!("Could not find endert at '{}'", path.to_string_lossy())
      });
    }

    let target = resolve_compile_target(compile_flags);
    let binary_name =
      runtime_archive_name("endert", &compile_flags.engine, &target);
    let archive_data = self
      .load_runtime_archive(&binary_name)
      .await
      .context("Setting up base binary.")?;
    let read_file = |path: &Path| -> Result<Vec<u8>, AnyError> {
      std::fs::read(path).with_context(|| format!("Reading {}", path.display()))
    };
    let temp_dir = tempfile::TempDir::new()?;
    let base_binary_path = archive::unpack_into_dir(archive::UnpackArgs {
      exe_name: if target.contains("windows") {
        "endert.exe"
      } else {
        "endert"
      },
      archive_name: &binary_name,
      archive_data: &archive_data,
      dest_path: temp_dir.path(),
    })?;
    let base_binary = read_file(&base_binary_path)?;
    drop(temp_dir); // delete the temp dir
    Ok(base_binary)
  }

  async fn get_desktop_base_binary(
    &self,
    compile_flags: &CompileFlags,
  ) -> Result<Vec<u8>, AnyError> {
    // For development: check ENDERT_DESKTOP_BIN env var or look
    // for libendert next to the ende executable.
    if let Some(path) = get_dev_desktop_binary_path() {
      if compile_flags.engine == JavaScriptEngine::QuickJs {
        log::warn!(
          "--engine quickjs is ignored when using the development libendert at {}",
          path.to_string_lossy()
        );
      }
      log::debug!("Resolved libendert: {}", path.to_string_lossy());
      return std::fs::read(&path).with_context(|| {
        format!("Could not find libendert at '{}'", path.to_string_lossy())
      });
    }

    let target = resolve_compile_target(compile_flags);
    let lib_ext = if target.contains("darwin") {
      "dylib"
    } else if target.contains("windows") {
      "dll"
    } else {
      "so"
    };
    let lib_name = if target.contains("windows") {
      format!("endert.{lib_ext}")
    } else {
      format!("libendert.{lib_ext}")
    };
    let binary_name =
      runtime_archive_name("libendert", &compile_flags.engine, &target);
    let archive_data = self
      .load_runtime_archive(&binary_name)
      .await
      .context("Setting up desktop base binary.")?;
    let read_file = |path: &Path| -> Result<Vec<u8>, AnyError> {
      std::fs::read(path).with_context(|| format!("Reading {}", path.display()))
    };
    let temp_dir = tempfile::TempDir::new()?;
    let base_binary_path = archive::unpack_into_dir(archive::UnpackArgs {
      exe_name: &lib_name,
      archive_name: &binary_name,
      archive_data: &archive_data,
      dest_path: temp_dir.path(),
    })?;
    let base_binary = read_file(&base_binary_path)?;
    drop(temp_dir);
    Ok(base_binary)
  }

  /// Reads the runtime archive `archive_name` of this version from the
  /// download cache, or downloads it into the cache. (Ende only.) When this
  /// `ende` has the runtime archive sums (a release build, see
  /// runtime_sums.rs), the archive must match its sum: a cached archive that
  /// doesn't is downloaded again, and a download that doesn't is refused and
  /// not cached. An archive without a sum is refused before any download.
  async fn load_runtime_archive(
    &self,
    archive_name: &str,
  ) -> Result<Vec<u8>, AnyError> {
    let sums = runtime_sums()?;
    let expected = match &sums {
      Some(sums) => Some(expected_runtime_sum(sums, archive_name)?),
      None => {
        log::debug!(
          "This ende has no runtime archive sums (it isn't a release build), so {archive_name} isn't checked."
        );
        None
      }
    };

    let binary_path_suffix =
      format!("release/v{}/{}", ENDE_VERSION_INFO.ende, archive_name);
    let binary_path = self.ende_dir.dl_folder_path().join(&binary_path_suffix);
    log::debug!("Resolved runtime archive: {}", binary_path.display());

    if binary_path.exists() {
      let data = std::fs::read(&binary_path)
        .with_context(|| format!("Reading {}", binary_path.display()))?;
      let Some(expected) = &expected else {
        return Ok(data);
      };
      // Not deleted: the download's atomic write replaces it, and another
      // `ende` may have just written a good one there.
      match check_runtime_sum(&data, expected) {
        Ok(()) => return Ok(data),
        Err(actual) => log::warn!(
          "{} The cached runtime archive {} does not match the SHA-256 sum embedded in ende, so it is downloaded again.\n  expected: {expected}\n  actual:   {actual}",
          crate::colors::yellow("Warning"),
          binary_path.display(),
        ),
      }
    }
    self
      .download_base_binary(
        &binary_path,
        &binary_path_suffix,
        archive_name,
        expected.as_deref(),
      )
      .await
  }

  /// Downloads a runtime archive and caches it at `output_path`. With
  /// `expected` (Ende only), refuses an archive with another SHA-256 sum
  /// before caching it.
  async fn download_base_binary(
    &self,
    output_path: &Path,
    binary_path_suffix: &str,
    archive_name: &str,
    expected: Option<&str>,
  ) -> Result<Vec<u8>, AnyError> {
    let download_url = runtime_download_url(binary_path_suffix);
    let response = {
      let progress_bars = ProgressBar::new(ProgressBarStyle::DownloadBars);
      let progress = progress_bars.update(&download_url);

      self
        .http_client_provider
        .get_or_create()?
        .download_with_progress_and_retries(
          download_url.parse()?,
          &Default::default(),
          &progress,
        )
        .await?
    };
    let bytes = response
      .into_bytes()
      .with_context(|| format!("Failed downloading '{}'", download_url))?;
    // (Ende only.)
    if let Some(expected) = expected
      && let Err(actual) = check_runtime_sum(&bytes, expected)
    {
      bail!(
        "The runtime archive {archive_name} downloaded from {download_url} does not match the SHA-256 sum embedded in ende, so it was not used or saved.\n  expected: {expected}\n  actual:   {actual}"
      );
    }

    let create_dir_all = |dir: &Path| {
      std::fs::create_dir_all(dir)
        .with_context(|| format!("Creating {}", dir.display()))
    };
    create_dir_all(output_path.parent().unwrap())?;
    atomic_write_file_with_retries(
      &CliSys::default(),
      output_path,
      &bytes,
      CACHE_PERM,
    )
    .with_context(|| format!("Writing {}", output_path.display()))?;
    Ok(bytes)
  }

  /// This functions creates a standalone ende binary by appending a bundle
  /// and magic trailer to the currently executing binary.
  async fn write_standalone_binary(
    &self,
    options: WriteBinOptions<'_>,
    original_bin: Vec<u8>,
    desktop_identity: DesktopIdentity,
  ) -> Result<(), AnyError> {
    let WriteBinOptions {
      writer,
      display_output_filename,
      graph,
      entrypoint,
      include_paths,
      exclude_paths,
      compile_flags,
      desktop_bundle,
    } = options;
    let ca_data = match self.cli_options.ca_data() {
      Some(CaData::File(ca_file)) => Some(
        std::fs::read(ca_file).with_context(|| format!("Reading {ca_file}"))?,
      ),
      Some(CaData::Bytes(bytes)) => Some(bytes.clone()),
      None => None,
    };
    let mut vfs = VfsBuilder::new();
    for path in exclude_paths {
      vfs.add_exclude_path(path);
    }
    let progress_bar = ProgressBar::new(ProgressBarStyle::ProgressBars);
    for include_file in include_paths {
      let path = deno_path_util::url_to_file_path(include_file)?;
      vfs
        .add_path(&path)
        .with_context(|| format!("Including {}", path.display()))?;
    }
    let specifiers_count = graph.specifiers_count();
    let mut specifier_store = SpecifierStore::with_capacity(specifiers_count);
    let mut remote_modules_store =
      SpecifierDataStore::with_capacity(specifiers_count);
    let mut asset_module_urls = graph.asset_module_urls();
    let progress =
      progress_bar.update_with_prompt(ProgressMessagePrompt::Compile, "");
    progress.set_total_size(specifiers_count as u64);
    let mut modules_done: u64 = 0;
    // todo(dsherret): transpile in parallel
    for module in graph.modules() {
      if module.specifier().scheme() == "data" {
        continue; // don't store data urls as an entry as they're in the code
      }
      let mut maybe_source_map = None;
      let mut maybe_transpiled = None;
      let (maybe_original_source, media_type) = match module {
        deno_graph::Module::Js(m) => {
          let specifier = &m.specifier;
          let original_bytes = match m.source.try_get_original_bytes() {
            Some(bytes) => bytes,
            None => self.load_asset_bypass_permissions(specifier).await?.source,
          };
          if m.media_type.is_emittable() {
            let (source, source_map) =
              self.emitter.emit_source_for_ende_compile(
                &m.specifier,
                m.media_type,
                ModuleKind::Esm,
                &m.source.text,
              )?;
            if source != m.source.text.as_ref() {
              maybe_source_map = Some(source_map.into_bytes());
              maybe_transpiled = Some(source.into_bytes());
            }
          }
          (Some(original_bytes), m.media_type)
        }
        deno_graph::Module::Json(m) => {
          let original_bytes = match m.source.try_get_original_bytes() {
            Some(bytes) => bytes,
            None => {
              self
                .load_asset_bypass_permissions(&m.specifier)
                .await?
                .source
            }
          };
          (Some(original_bytes), m.media_type)
        }
        deno_graph::Module::Wasm(m) => {
          (Some(m.source.clone()), MediaType::Wasm)
        }
        deno_graph::Module::Npm(_)
        | deno_graph::Module::Node(_)
        | deno_graph::Module::External(_) => (None, MediaType::Unknown),
      };
      if let Some(original_source) = maybe_original_source {
        asset_module_urls.swap_remove(module.specifier());
        if module.specifier().scheme() == "file" {
          let file_path = deno_path_util::url_to_file_path(module.specifier())?;
          vfs
            .add_file_with_data(
              &file_path,
              ende_lib::standalone::virtual_fs::AddFileDataOptions {
                data: original_source.to_vec(),
                maybe_transpiled,
                maybe_source_map,
                mtime: file_path
                  .metadata()
                  .ok()
                  .and_then(|m| m.modified().ok()),
              },
            )
            .with_context(|| {
              format!("Failed adding '{}'", file_path.display())
            })?;
        } else {
          let specifier_id = specifier_store.get_or_add(module.specifier());
          remote_modules_store.add(
            specifier_id,
            RemoteModuleEntry {
              media_type,
              is_valid_utf8: is_valid_utf8(&original_source),
              data: Cow::Owned(original_source.to_vec()),
              maybe_transpiled: maybe_transpiled.map(Cow::Owned),
              maybe_source_map: maybe_source_map.map(Cow::Owned),
            },
          );
        }
      }
      modules_done += 1;
      progress.set_position(modules_done);
    }
    drop(progress);

    for url in asset_module_urls {
      if graph.try_get(url).is_err() {
        // skip because there was an error loading this module
        continue;
      }
      match url.scheme() {
        "file" => {
          let file_path = deno_path_util::url_to_file_path(url)?;
          vfs.add_path(&file_path)?;
        }
        "http" | "https" => {
          let specifier_id = specifier_store.get_or_add(url);
          if !remote_modules_store.contains(specifier_id) {
            // it's ok to bypass permissions here because we verified the module
            // loaded successfully in the graph
            let file = self.load_asset_bypass_permissions(url).await?;
            remote_modules_store.add(
              specifier_id,
              RemoteModuleEntry {
                media_type: MediaType::from_specifier_and_headers(
                  &file.url,
                  file.maybe_headers.as_ref(),
                ),
                is_valid_utf8: is_valid_utf8(&file.source),
                data: Cow::Owned(file.source.to_vec()),
                maybe_source_map: None,
                maybe_transpiled: None,
              },
            );
          }
        }
        _ => {}
      }
    }

    let mut redirects_store =
      SpecifierDataStore::with_capacity(graph.redirects.len());
    for (from, to) in &graph.redirects {
      redirects_store.add(
        specifier_store.get_or_add(from),
        specifier_store.get_or_add(to),
      );
    }

    if let Some(import_map) = self.workspace_resolver.maybe_import_map()
      && let Ok(file_path) = url_to_file_path(import_map.base_url())
      && let Some(import_map_parent_dir) = file_path.parent()
    {
      // tell the vfs about the import map's parent directory in case it
      // falls outside what the root of where the VFS will be based
      vfs.add_possible_min_root_dir(import_map_parent_dir);
    }
    let vfs = vfs.build();

    let root_dir_url = match &vfs.root_path {
      WindowsSystemRootablePath::Path(dir) => {
        Some(url_from_directory_path(dir)?)
      }
      WindowsSystemRootablePath::WindowSystemRoot => None,
    };
    let root_dir_url = match &root_dir_url {
      Some(url) => StandaloneRelativeFileBaseUrl::Path(url),
      None => StandaloneRelativeFileBaseUrl::WindowsSystemRoot,
    };

    let code_cache_key = if self.cli_options.code_cache_enabled() {
      let mut hasher = FastInsecureHasher::new_ende_versioned();
      for module in graph.modules() {
        if let Some(source) = module.source() {
          hasher
            .write(root_dir_url.specifier_key(module.specifier()).as_bytes());
          hasher.write(source.as_bytes());
        }
      }
      Some(hasher.finish())
    } else {
      None
    };

    let env_vars_from_env_file = {
      let mut aggregated_env_vars = IndexMap::new();
      // (Ende only.) Every file's tokens, as `ende run` ranks them.
      let mut auth_tokens = crate::util::env::EnvFileAuthTokens::default();
      for env_file_name in self.cli_options.env_file_names().rev() {
        match ende_dotenv::find_path_and_content(
          &CliSys::default(),
          self.cli_options.initial_cwd(),
          env_file_name,
        ) {
          Ok(Some((env_file_path, content))) => {
            match get_file_env_vars(
              &env_file_path,
              &content,
              self.cli_options.log_level(),
              &mut auth_tokens,
            ) {
              Ok(env_vars) => {
                // (Ende only.) The files come last first, and the first value
                // seen wins, so the later file wins, as in `ende run`.
                for (key, value) in env_vars {
                  aggregated_env_vars.entry(key).or_insert(value);
                }
                log::info!(
                  "{} Environment variables from the file \"{}\" were embedded in the generated executable file",
                  crate::colors::yellow("Warning"),
                  env_file_path.display()
                );
              }
              Err(e) => {
                handle_dotenv_error(
                  &e,
                  &env_file_path,
                  self.cli_options.log_level(),
                );
              }
            };
          }
          Ok(None) => {
            handle_dotenv_not_found(
              env_file_name,
              self.cli_options.log_level(),
            );
          }
          Err(e) => {
            handle_dotenv_io_error(&e, self.cli_options.log_level());
          }
        };
      }
      // (Ende only.) Under one name; the binary puts them with env files'
      // tokens again (see `endert::load_env_vars`).
      if let Some(tokens) = auth_tokens.joined() {
        aggregated_env_vars.insert("ENDE_AUTH_TOKENS".to_string(), tokens);
      }
      aggregated_env_vars
    };

    output_vfs(&vfs, display_output_filename);

    let preload_modules = self
      .cli_options
      .preload_modules()?
      .into_iter()
      .map(|s| root_dir_url.specifier_key(&s).into_owned())
      .collect::<Vec<_>>();

    let app_name = resolve_app_name(
      compile_flags,
      display_output_filename,
      self.is_desktop,
    )?;
    let DesktopIdentity {
      app_identifier,
      app_origin_host,
    } = desktop_identity;
    // `ende desktop` has already parsed the desktop config, but don't fall
    // back to the defaults if it's invalid.
    let initial_window = if self.is_desktop {
      self
        .cli_options
        .start_dir
        .to_desktop_config()?
        .initial_window
        .as_ref()
        .map(|w| InitialWindowConfig {
          width: w.width,
          height: w.height,
          frameless: w.frameless,
          no_activate: w.no_activate,
          transparent_titlebar: w.transparent_titlebar,
          transparent: w.transparent,
          show_on_first_load: w.show_on_first_load,
        })
        .unwrap_or_default()
    } else {
      InitialWindowConfig::default()
    };

    // Like `initial_window`: an invalid config must not build an app
    // without its update key.
    let release_public_key = if self.is_desktop {
      self
        .cli_options
        .start_dir
        .to_desktop_config()?
        .release
        .as_ref()
        .and_then(|r| r.public_key)
    } else {
      None
    };

    let metadata = Metadata {
      argv: compile_flags.args.clone(),
      seed: self.cli_options.seed(),
      code_cache_key,
      location: self.cli_options.location_flag().clone(),
      permissions: self.cli_options.permissions_options()?,
      v8_flags: construct_v8_flags(
        &get_default_v8_flags(),
        self.cli_options.v8_flags(),
        vec![],
      ),
      unsafely_ignore_certificate_errors: self
        .cli_options
        .unsafely_ignore_certificate_errors()
        .clone(),
      log_level: self.cli_options.log_level(),
      ca_stores: self.cli_options.ca_stores().clone(),
      ca_data,
      env_vars_from_env_file,
      entrypoint_key: root_dir_url.specifier_key(entrypoint).into_owned(),
      preload_modules,
      workspace_resolver: SerializedWorkspaceResolver {
        import_map: self.workspace_resolver.maybe_import_map().map(|i| {
          SerializedWorkspaceResolverImportMap {
            specifier: if i.base_url().scheme() == "file" {
              root_dir_url.specifier_key(i.base_url()).into_owned()
            } else {
              // just make a remote url local
              ende_config::ende_json::DEFAULT_CONFIG_FILE_NAME.to_string()
            },
            json: i.to_json(),
          }
        }),
        jsr_pkgs: self
          .workspace_resolver
          .jsr_packages()
          .iter()
          .map(|pkg| SerializedResolverWorkspaceJsrPackage {
            relative_base: root_dir_url.specifier_key(&pkg.base).into_owned(),
            name: pkg.name.clone(),
            version: pkg.version.clone(),
            exports: pkg.exports.clone(),
          })
          .collect(),
      },
      unstable_config: UnstableConfig {
        legacy_flag_enabled: false,
        features: self
          .cli_options
          .unstable_features()
          .into_iter()
          .map(|s| s.to_string())
          .collect(),
        lazy_dynamic_imports: self.cli_options.unstable_lazy_dynamic_imports(),
        raw_imports: self.cli_options.unstable_raw_imports(),
        sloppy_imports: self.cli_options.unstable_sloppy_imports(),
      },
      otel_config: self.cli_options.otel_config(),
      vfs_case_sensitivity: vfs.case_sensitivity,
      self_extracting: if compile_flags.self_extracting {
        let mut hasher = FastInsecureHasher::new_ende_versioned();
        for file in &vfs.files {
          hasher.write_u64(file.len() as u64);
          hasher.write(file);
        }
        Some(format!("{:016x}", hasher.finish()))
      } else {
        None
      },
      // Bake in a stable app identity so origin-bound storage
      // (`localStorage`, `caches`) persists to a per-app
      // directory at runtime. Prefer an explicit `--app-name`, otherwise derive
      // it from the output file name (minus any executable extension Ende adds).
      // Resolving here keeps the identity stable even if the binary is later
      // renamed. The name is already validated in `write_bin` (via
      // `resolve_app_name`).
      app_name: Some(app_name),
      app_version: self
        .cli_options
        .workspace()
        .root_ende_json()
        .and_then(|c| c.json.version.clone()),
      error_reporting_url: self
        .cli_options
        .start_dir
        .to_desktop_config()
        .ok()
        .and_then(|c| c.error_reporting.as_ref()?.url.clone()),
      release_base_url: self
        .cli_options
        .start_dir
        .to_desktop_config()
        .ok()
        .and_then(|c| c.release.as_ref()?.base_url.clone()),
      release_public_key,
      app_identifier,
      app_origin_host,
      desktop_backend: self
        .cli_options
        .desktop_backend()
        .map(ToString::to_string),
      initial_window,
      desktop_bundle: desktop_bundle.cloned(),
      dev_source_root: match &vfs.root_path {
        WindowsSystemRootablePath::Path(dir)
          if self.cli_options.is_desktop_dev_run() =>
        {
          Some(dir.clone())
        }
        _ => None,
      },
    };

    let (data_section_bytes, section_sizes) = serialize_binary_data_section(
      &metadata,
      &specifier_store.for_serialization(&root_dir_url),
      &redirects_store,
      &remote_modules_store,
      &vfs,
    )
    .context("Serializing binary data section.")?;

    log::info!(
      "\n{} {}",
      crate::colors::bold("Files:"),
      crate::util::display::human_size(section_sizes.vfs as f64)
    );
    log::info!(
      "{} {}",
      crate::colors::bold("Metadata:"),
      crate::util::display::human_size(section_sizes.metadata as f64)
    );
    log::info!(
      "{} {}\n",
      crate::colors::bold("Remote modules:"),
      crate::util::display::human_size(section_sizes.remote_modules as f64)
    );

    write_binary_bytes(writer, original_bin, data_section_bytes, compile_flags)
      .context("Writing binary bytes")
  }

  async fn load_asset_bypass_permissions(
    &self,
    specifier: &ModuleSpecifier,
  ) -> Result<
    ende_cache_dir::file_fetcher::File,
    ende_resolver::file_fetcher::FetchError,
  > {
    self
      .file_fetcher
      .fetch_with_options(
        specifier,
        FetchPermissionsOptionRef::AllowAll,
        FetchOptions {
          local: FetchLocalOptions {
            include_mtime: false,
          },
          maybe_auth: None,
          maybe_accept: None,
          maybe_cache_setting: Some(
            &ende_cache_dir::file_fetcher::CacheSetting::Use,
          ),
          project_boundary: None,
        },
      )
      .await
  }
}

#[allow(clippy::too_many_arguments, reason = "private code")]
fn write_binary_bytes(
  mut file_writer: File,
  original_bin: Vec<u8>,
  data_section_bytes: Vec<u8>,
  compile_flags: &CompileFlags,
) -> Result<(), AnyError> {
  let target = resolve_compile_target(compile_flags);
  if target.contains("linux") {
    libsui::Elf::new(&original_bin).append(
      "d3n0l4nd",
      &data_section_bytes,
      &mut file_writer,
    )?;
  } else if target.contains("windows") {
    let mut pe = libsui::PortableExecutable::from(&original_bin)?;
    if let Some(icon) = compile_flags.icon.as_ref() {
      let icon = std::fs::read(icon)?;
      pe = pe.set_icon(&icon)?;
    }

    pe.write_resource("d3n0l4nd", data_section_bytes)?
      .build(&mut file_writer)?;
  } else if target.contains("darwin") {
    libsui::Macho::from(original_bin)?
      .write_section("d3n0l4nd", data_section_bytes)?
      .build_and_sign(&mut file_writer)?;
  }
  Ok(())
}

struct BinaryDataSectionSizes {
  metadata: usize,
  remote_modules: usize,
  vfs: usize,
}

/// Binary format:
/// * d3n0l4nd
/// * <metadata_len><metadata>
/// * <specifiers>
/// * <redirects>
/// * <remote_modules>
/// * <vfs_headers_len><vfs_headers>
/// * <vfs_file_data_len><vfs_file_data>
/// * d3n0l4nd
#[allow(clippy::too_many_arguments, reason = "private code")]
fn serialize_binary_data_section(
  metadata: &Metadata,
  specifiers: &SpecifierStoreForSerialization,
  redirects: &SpecifierDataStore<SpecifierId>,
  remote_modules: &SpecifierDataStore<RemoteModuleEntry<'_>>,
  vfs: &BuiltVfs,
) -> Result<(Vec<u8>, BinaryDataSectionSizes), AnyError> {
  let metadata = serde_json::to_string(metadata)?;
  let serialized_vfs = serde_json::to_string(&vfs.entries)?;

  let remote_modules_len = Cell::new(0);
  let metadata_len = Cell::new(0);
  let vfs_len = Cell::new(0);

  let bytes = capacity_builder::BytesBuilder::build(|builder| {
    builder.append(MAGIC_BYTES);
    // 1. Metadata
    {
      builder.append_le(metadata.len() as u64);
      builder.append(&metadata);
    }
    metadata_len.set(builder.len());
    // 2. Specifiers
    builder.append(specifiers);
    // 3. Redirects
    redirects.serialize(builder);
    // 4. Remote modules
    remote_modules.serialize(builder);
    remote_modules_len.set(builder.len() - metadata_len.get());
    // 5. VFS
    {
      builder.append_le(serialized_vfs.len() as u64);
      builder.append(&serialized_vfs);
      let vfs_bytes_len = vfs.files.iter().map(|f| f.len() as u64).sum::<u64>();
      builder.append_le(vfs_bytes_len);
      for file in &vfs.files {
        builder.append(file);
      }
    }
    vfs_len.set(builder.len() - remote_modules_len.get());

    // write the magic bytes at the end so we can use it
    // to make sure we've deserialized correctly
    builder.append(MAGIC_BYTES);
  })?;

  Ok((
    bytes,
    BinaryDataSectionSizes {
      metadata: metadata_len.get(),
      remote_modules: remote_modules_len.get(),
      vfs: vfs_len.get(),
    },
  ))
}

fn get_endert_path(ende_exe: PathBuf) -> Option<OsString> {
  let mut endert = ende_exe;
  endert.set_file_name(if cfg!(windows) {
    "endert.exe"
  } else {
    "endert"
  });
  endert.exists().then(|| endert.into_os_string())
}

/// (Ende only.) Defines `RUNTIME_SUMS`: the contents of the release's
/// `runtime_sums.txt` (see runtime_sums.rs), or `None` in a build that isn't a
/// release. Written by `embed_runtime_sums` in cli/build.rs.
mod embedded_runtime_sums {
  include!(concat!(env!("OUT_DIR"), "/runtime_sums.rs"));
}
use embedded_runtime_sums::RUNTIME_SUMS;

/// (Ende only.) Tests set it to a `runtime_sums.txt` to check runtime
/// archives in a build without embedded sums; a release build ignores it. It
/// also turns off the lookup of `endert` and `libendert` next to an `ende` in
/// `target/`, so `ende compile` reads the cache or downloads.
const TESTING_RUNTIME_SUMS_ENV: &str = "ENDE_TESTING_RUNTIME_SUMS";

/// (Ende only.) Whether to look for `endert` and `libendert` next to an
/// `ende` in a `target/` folder. Only dev builds do: a release `ende` uses
/// only runtimes it checked (or `ENDERT_BIN`/`ENDERT_DESKTOP_BIN`, which the
/// user names), even when it is installed in a folder called `target`.
fn may_use_runtime_next_to_ende() -> bool {
  RUNTIME_SUMS.is_none() && testing_runtime_sums_path().is_none()
}

/// (Ende only.)
fn testing_runtime_sums_path() -> Option<OsString> {
  if RUNTIME_SUMS.is_some() {
    return None;
  }
  env::var_os(TESTING_RUNTIME_SUMS_ENV)
}

/// (Ende only.) The sums to check runtime archives against, if any.
fn runtime_sums() -> Result<Option<Cow<'static, str>>, AnyError> {
  if let Some(sums) = RUNTIME_SUMS {
    return Ok(Some(Cow::Borrowed(sums)));
  }
  let Some(path) = testing_runtime_sums_path() else {
    return Ok(None);
  };
  let sums = std::fs::read_to_string(&path).with_context(|| {
    format!(
      "Reading {TESTING_RUNTIME_SUMS_ENV}={}",
      path.to_string_lossy()
    )
  })?;
  Ok(Some(Cow::Owned(sums)))
}

/// (Ende only.) The SHA-256 sum `sums` (a `runtime_sums.txt`) lists for the
/// runtime archive `archive_name`.
fn expected_runtime_sum(
  sums: &str,
  archive_name: &str,
) -> Result<String, AnyError> {
  parse_sha256sum(sums, archive_name)
    .map(|sum| sum.to_ascii_lowercase())
    .ok_or_else(|| {
      ende_core::anyhow::anyhow!(
        "No SHA-256 sum for the runtime archive {archive_name} is embedded in this ende, so it can't be checked. Ende releases publish the V8 runtime archives (not --engine quickjs) for {}.",
        RELEASE_TARGETS.join(", ")
      )
    })
}

/// (Ende only.) Checks `data` has the SHA-256 sum `expected` (lowercase hex);
/// when it doesn't, returns its actual sum.
fn check_runtime_sum(data: &[u8], expected: &str) -> Result<(), String> {
  let actual = ende_lib::util::checksum::r#gen(&[data]);
  if actual == expected {
    Ok(())
  } else {
    Err(actual)
  }
}

fn runtime_download_url(binary_path_suffix: &str) -> String {
  // (Ende only.) Tests point it at the test server, as with
  // ENDE_DONT_USE_INTERNAL_BASE_UPGRADE_URL in cli/tools/upgrade.rs.
  let base_url = env::var("ENDE_DONT_USE_INTERNAL_BASE_RUNTIME_URL")
    .map(Cow::Owned)
    .unwrap_or(Cow::Borrowed("https://dl.ende.sh"));
  format!("{}/{binary_path_suffix}", base_url.trim_end_matches('/'))
}

fn runtime_archive_name(
  prefix: &str,
  engine: &JavaScriptEngine,
  target: &str,
) -> String {
  format!("{prefix}{}-{target}.zip", engine.artifact_suffix())
}

/// Reads a development override env var, falling back to its deprecated
/// pre-rename name with a warning.
fn dev_env_var_os(name: &str, legacy_name: &str) -> Option<OsString> {
  env::var_os(name).or_else(|| {
    let value = env::var_os(legacy_name)?;
    log::warn!(
      "{} {legacy_name} is deprecated. Use {name} instead.",
      crate::colors::yellow("Warning")
    );
    Some(value)
  })
}

fn get_dev_binary_path() -> Option<OsString> {
  dev_env_var_os("ENDERT_BIN", "DENORT_BIN").or_else(|| {
    // (Ende only.)
    if !may_use_runtime_next_to_ende() {
      return None;
    }
    env::current_exe().ok().and_then(|exec_path| {
      if exec_path
        .components()
        .any(|component| component == Component::Normal("target".as_ref()))
      {
        get_endert_path(exec_path)
      } else {
        None
      }
    })
  })
}

fn get_libendert_path(ende_exe: PathBuf) -> Option<OsString> {
  let mut libendert = ende_exe;
  if cfg!(target_os = "macos") {
    libendert.set_file_name("libendert.dylib");
  } else if cfg!(windows) {
    libendert.set_file_name("endert.dll");
  } else {
    libendert.set_file_name("libendert.so");
  }
  libendert.exists().then(|| libendert.into_os_string())
}

fn get_dev_desktop_binary_path() -> Option<OsString> {
  dev_env_var_os("ENDERT_DESKTOP_BIN", "DENORT_DESKTOP_BIN").or_else(|| {
    // (Ende only.)
    if !may_use_runtime_next_to_ende() {
      return None;
    }
    env::current_exe().ok().and_then(|exec_path| {
      if exec_path
        .components()
        .any(|component| component == Component::Normal("target".as_ref()))
      {
        // Prefer release libendert (optimized) over debug.
        let target_dir = exec_path.parent().and_then(|p| p.parent());
        target_dir
          .and_then(|d| {
            get_libendert_path(d.join("release").join("libendert.dylib"))
          })
          .or_else(|| get_libendert_path(exec_path.clone()))
      } else {
        None
      }
    })
  })
}

/// This function returns the environment variables specified
/// in the passed environment file.
fn get_file_env_vars(
  file_path: &Path,
  content: &str,
  // (Ende only.) So `-q` hides the warning for a refused name.
  log_level: Option<log::Level>,
  // (Ende only.) Takes the file's tokens.
  auth_tokens: &mut crate::util::env::EnvFileAuthTokens,
) -> Result<IndexMap<String, String>, ende_dotenv::ParseError> {
  let mut file_env_vars = IndexMap::new();
  for item in ende_dotenv::from_content_sanitized_iter_with_substitution(
    &CliSys::default(),
    content,
  )? {
    let Ok((key, val)) = item else {
      continue; // this failure will be warned about on load
    };
    // (Ende only.)
    if auth_tokens.take(std::ffi::OsStr::new(&key), &val) {
      continue;
    }
    // (Ende only.) As when loading env files: not Ende's folder or registry
    // variables.
    if !crate::util::env::may_set_from_env_file(
      std::ffi::OsStr::new(&key),
      file_path,
      log_level,
    ) {
      continue;
    }
    // (Ende only.) The first in a file wins, as in `ende run`.
    file_env_vars.entry(key).or_insert(val);
  }
  // (Ende only.)
  auth_tokens.end_file();
  Ok(file_env_vars)
}

/// This function sets the subsystem field in the PE header to 2 (GUI subsystem)
/// For more information about the PE header: https://learn.microsoft.com/en-us/windows/win32/debug/pe-format
fn set_windows_binary_to_gui(bin: &mut [u8]) -> Result<(), AnyError> {
  // The binary can be any file (`ENDERT_BIN`), so nothing in it is trusted to
  // be in bounds.
  const NOT_PE: &str =
    "cannot set the GUI subsystem: the runtime binary is not a valid PE file";
  fn read_u16(bin: &[u8], at: Option<usize>) -> Option<u16> {
    let at = at?;
    let bytes = bin.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
  }

  // Get the PE header offset located in an i32 found at offset 60
  // See: https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#ms-dos-stub-image-only
  let Some(start_pe) = bin
    .get(60..64)
    .and_then(|bytes| bytes.try_into().ok())
    .map(u32::from_le_bytes)
  else {
    bail!(NOT_PE);
  };
  let start_pe = start_pe as usize;

  // Get image type (PE32 or PE32+) indicates whether the binary is 32 or 64 bit
  // The used offset and size values can be found here:
  // https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#optional-header-image-only
  let magic_32 = read_u16(bin, start_pe.checked_add(28));
  let magic_64 = read_u16(bin, start_pe.checked_add(24));

  // Take the standard fields size for the current architecture (32 or 64 bit)
  // This is the ofset for the Windows-Specific fields
  let standard_fields_size = if magic_32 == Some(0x10b) {
    28
  } else if magic_64 == Some(0x20b) {
    24
  } else {
    bail!("Could not find a matching magic field in the PE header")
  };

  // Set the subsystem field (offset 68) to 2 (GUI subsystem)
  // For all possible options, see: https://learn.microsoft.com/en-us/windows/win32/debug/pe-format#optional-header-windows-specific-fields-image-only
  let subsystem_offset = 68;
  let subsystem: u16 = 2;
  let Some(field) = start_pe
    .checked_add(standard_fields_size + subsystem_offset)
    .and_then(|start| Some(start..start.checked_add(2)?))
    .and_then(|range| bin.get_mut(range))
  else {
    bail!(NOT_PE);
  };
  field.copy_from_slice(&subsystem.to_le_bytes());
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::check_runtime_sum;
  use super::default_app_name;
  use super::expected_runtime_sum;
  use super::runtime_archive_name;
  use super::runtime_download_url;
  use super::set_windows_binary_to_gui;
  use crate::args::JavaScriptEngine;

  /// A PE32+ file reduced to what `set_windows_binary_to_gui` reads: the
  /// offset of the PE header at 60 and the optional header's magic.
  fn minimal_pe(pe_offset: u32) -> Vec<u8> {
    let start_pe = pe_offset as usize;
    let mut bin = vec![0u8; start_pe + 24 + 68 + 2];
    bin[60..64].copy_from_slice(&pe_offset.to_le_bytes());
    bin[start_pe + 24..start_pe + 26].copy_from_slice(&0x20b_u16.to_le_bytes());
    bin
  }

  // `ENDERT_BIN` can point at any file.
  #[test]
  fn windows_gui_subsystem_is_set_in_a_pe_file() {
    let mut bin = minimal_pe(64);
    set_windows_binary_to_gui(&mut bin).unwrap();
    let at = 64 + 24 + 68;
    assert_eq!(&bin[at..at + 2], &2_u16.to_le_bytes());
  }

  #[test]
  fn windows_gui_subsystem_of_a_file_that_is_not_a_pe_is_an_error() {
    let mut huge_offset = minimal_pe(64);
    huge_offset[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut no_magic = minimal_pe(64);
    no_magic[64 + 24..64 + 26].fill(0);
    let mut truncated = minimal_pe(64);
    truncated.truncate(64 + 25);
    for mut bin in [
      Vec::new(),
      vec![0; 63],
      vec![0; 64],
      b"#!/bin/sh\nexit 0\n".to_vec(),
      huge_offset,
      no_magic,
      truncated,
    ] {
      assert!(
        set_windows_binary_to_gui(&mut bin).is_err(),
        "{}",
        bin.len()
      );
    }
  }

  // (Ende only.) Abbreviated: a real one lists all 8 archives.
  const RUNTIME_SUMS: &str = "\
# version: v2026.11.10
b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  endert-aarch64-apple-darwin.zip
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  libendert-aarch64-apple-darwin.zip
";

  // (Ende only.)
  #[test]
  fn expected_runtime_sum_finds_the_archive() {
    assert_eq!(
      expected_runtime_sum(RUNTIME_SUMS, "endert-aarch64-apple-darwin.zip")
        .unwrap(),
      "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
    );
    assert_eq!(
      expected_runtime_sum(RUNTIME_SUMS, "libendert-aarch64-apple-darwin.zip")
        .unwrap(),
      "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    );
  }

  // (Ende only.)
  #[test]
  fn expected_runtime_sum_refuses_an_archive_without_a_sum() {
    for archive in [
      "endert-quickjs-aarch64-apple-darwin.zip",
      "endert-x86_64-unknown-linux-gnu.zip",
      // not the `# version:` line
      "v2026.11.10",
    ] {
      let error = expected_runtime_sum(RUNTIME_SUMS, archive)
        .unwrap_err()
        .to_string();
      assert!(
        error.starts_with(&format!(
          "No SHA-256 sum for the runtime archive {archive} is embedded in this ende"
        )),
        "{error}"
      );
    }
  }

  // (Ende only.)
  #[test]
  fn check_runtime_sum_accepts_the_expected_sum() {
    assert_eq!(
      check_runtime_sum(
        b"hello world",
        "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
      ),
      Ok(())
    );
  }

  // (Ende only.)
  #[test]
  fn check_runtime_sum_returns_the_actual_sum_of_other_data() {
    assert_eq!(
      check_runtime_sum(
        b"hello world!",
        "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
      ),
      Err(
        "7509e5bda0c762d2bac7f90d758b5b2263fa01ccbc542ab5e3df163be08e6ca9"
          .to_string()
      )
    );
  }

  #[test]
  fn runtime_archive_names_include_engine_suffix() {
    let target = "aarch64-apple-darwin";
    assert_eq!(
      runtime_archive_name("endert", &JavaScriptEngine::V8, target),
      "endert-aarch64-apple-darwin.zip"
    );
    assert_eq!(
      runtime_archive_name("endert", &JavaScriptEngine::QuickJs, target),
      "endert-quickjs-aarch64-apple-darwin.zip"
    );
    assert_eq!(
      runtime_archive_name("libendert", &JavaScriptEngine::QuickJs, target),
      "libendert-quickjs-aarch64-apple-darwin.zip"
    );
  }

  #[test]
  fn runtime_download_url_uses_ende_host() {
    assert_eq!(
      runtime_download_url(
        "release/v2026.10.14.1/endert-aarch64-apple-darwin.zip"
      ),
      "https://dl.ende.sh/release/v2026.10.14.1/endert-aarch64-apple-darwin.zip"
    );
  }

  #[test]
  fn default_app_name_strips_only_ende_added_extensions() {
    assert_eq!(default_app_name("speedgraph.exe", false), "speedgraph");
    assert_eq!(default_app_name("speedgraph.so", false), "speedgraph.so");

    assert_eq!(default_app_name("speedgraph.dll", true), "speedgraph");
    assert_eq!(default_app_name("speedgraph.dylib", true), "speedgraph");
    assert_eq!(default_app_name("speedgraph.so", true), "speedgraph");
    assert_eq!(default_app_name("speed.graph.so", true), "speed.graph");
  }
}
