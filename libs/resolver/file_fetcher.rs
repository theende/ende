// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;

use boxed_error::Boxed;
use deno_error::JsError;
use deno_error::JsErrorBox;
use deno_graph::source::CacheInfo;
use deno_graph::source::CacheSetting as LoaderCacheSetting;
use deno_graph::source::LoadFuture;
use deno_graph::source::LoadResponse;
use deno_graph::source::Loader;
use deno_graph::source::LoaderChecksum;
use ende_cache_dir::GlobalHttpCacheRc;
use ende_cache_dir::GlobalHttpCacheSys;
use ende_cache_dir::HttpCacheRc;
use ende_cache_dir::file_fetcher::AuthTokens;
use ende_cache_dir::file_fetcher::BlobStore;
use ende_cache_dir::file_fetcher::CacheSetting;
use ende_cache_dir::file_fetcher::CachedOrRedirect;
use ende_cache_dir::file_fetcher::FetchCachedError;
use ende_cache_dir::file_fetcher::File;
use ende_cache_dir::file_fetcher::FileFetcherSys;
use ende_cache_dir::file_fetcher::FileOrRedirect;
use ende_cache_dir::file_fetcher::HttpClient;
use ende_cache_dir::file_fetcher::TooManyRedirectsError;
use ende_cache_dir::file_fetcher::UnsupportedSchemeError;
use ende_permissions::CheckSpecifierKind;
use ende_permissions::CheckedPath;
use ende_permissions::CheckedPathBuf;
use ende_permissions::PermissionCheckError;
use ende_permissions::PermissionState;
use ende_permissions::PermissionsContainer;
use ende_permissions::ProjectFolder;
use futures::FutureExt;
use futures::future::LocalBoxFuture;
use http::header;
use sys_traits::FsFileMetadata;
use sys_traits::FsMetadataValue;
use thiserror::Error;
use url::Url;

use crate::loader::MemoryFilesRc;

#[derive(Debug, Boxed, JsError)]
pub struct FetchError(pub Box<FetchErrorKind>);

#[derive(Debug, Error, JsError)]
pub enum FetchErrorKind {
  #[error(transparent)]
  #[class(inherit)]
  FetchNoFollow(#[from] FetchNoFollowError),
  #[error(transparent)]
  #[class(generic)]
  TooManyRedirects(#[from] TooManyRedirectsError),
}

#[derive(Debug, Boxed, JsError)]
pub struct FetchNoFollowError(pub Box<FetchNoFollowErrorKind>);

#[derive(Debug, Error, JsError)]
pub enum FetchNoFollowErrorKind {
  #[error(transparent)]
  #[class(inherit)]
  FetchNoFollow(#[from] ende_cache_dir::file_fetcher::FetchNoFollowError),
  #[error(transparent)]
  #[class(generic)]
  PermissionCheck(#[from] PermissionCheckError),
}

#[derive(Debug, Boxed, JsError)]
pub struct GetCachedSourceOrLocalError(
  pub Box<GetCachedSourceOrLocalErrorKind>,
);

#[derive(Debug, Error, JsError)]
pub enum GetCachedSourceOrLocalErrorKind {
  #[error(transparent)]
  #[class(inherit)]
  FetchLocal(#[from] ende_cache_dir::file_fetcher::FetchLocalError),
  #[error(transparent)]
  #[class(inherit)]
  FetchCached(#[from] ende_cache_dir::file_fetcher::FetchCachedError),
}

#[derive(Debug, Copy, Clone)]
pub enum FetchPermissionsOptionRef<'a> {
  AllowAll,
  Restricted(&'a PermissionsContainer, CheckSpecifierKind),
  RestrictedWithFileApiName(
    &'a PermissionsContainer,
    CheckSpecifierKind,
    &'a str,
  ),
}

#[derive(Debug, Default)]
pub struct FetchOptions<'a> {
  pub local: FetchLocalOptions,
  pub maybe_auth: Option<(header::HeaderName, header::HeaderValue)>,
  pub maybe_accept: Option<&'a str>,
  pub maybe_cache_setting: Option<&'a CacheSetting>,
  /// (Ende only.) See [`ProjectBoundary`].
  pub project_boundary: Option<ProjectBoundary<'a>>,
}

/// (Ende only.) For a local import that needs read access unless it comes
/// from inside `folder` (see `PermissionsContainer::check_import_outside_project`):
/// a read where the permission check resolved the path checks this there
/// too. `how` words a denial ("is imported as text").
#[derive(Debug, Clone, Copy)]
pub struct ProjectBoundary<'a> {
  pub folder: &'a ProjectFolder,
  pub how: &'a str,
}

pub type FetchLocalOptions = ende_cache_dir::file_fetcher::FetchLocalOptions;

pub struct FetchNoFollowOptions<'a> {
  pub local: FetchLocalOptions,
  pub maybe_auth: Option<(header::HeaderName, header::HeaderValue)>,
  pub maybe_accept: Option<&'a str>,
  pub maybe_cache_setting: Option<&'a CacheSetting>,
  pub maybe_checksum: Option<&'a LoaderChecksum>,
  /// (Ende only.) See [`ProjectBoundary`].
  pub project_boundary: Option<ProjectBoundary<'a>>,
}

impl<'a> FetchNoFollowOptions<'a> {
  fn into_ende_cache_dir_options(
    self,
  ) -> ende_cache_dir::file_fetcher::FetchNoFollowOptions<'a> {
    ende_cache_dir::file_fetcher::FetchNoFollowOptions {
      local: self.local,
      maybe_auth: self.maybe_auth,
      maybe_checksum: self
        .maybe_checksum
        .map(|c| ende_cache_dir::Checksum::new(c.as_str())),
      maybe_accept: self.maybe_accept,
      maybe_cache_setting: self.maybe_cache_setting,
    }
  }
}

#[sys_traits::auto_impl]
pub trait PermissionedFileFetcherSys:
  FileFetcherSys + sys_traits::EnvVar
{
}

#[allow(clippy::disallowed_types, reason = "definition")]
type PermissionedFileFetcherRc<TBlobStore, TSys, THttpClient> =
  ende_maybe_sync::MaybeArc<
    PermissionedFileFetcher<TBlobStore, TSys, THttpClient>,
  >;

/// (Ende only.) Opens a local file where
/// `PermissionsContainer::check_file_import` resolved it, so that the read
/// reaches the file the check approved. The CLI's refuses symlinks anywhere
/// on the path and asks the opened file where it is (`ende_fs::verified`).
pub trait CheckedFileOpener<TFile>:
  std::fmt::Debug + ende_maybe_sync::MaybeSend + ende_maybe_sync::MaybeSync
{
  /// Opens `path` for reading.
  fn open_checked(
    &self,
    path: &CheckedPath,
  ) -> std::io::Result<CheckedOpen<TFile>>;
}

/// (Ende only.) What [`CheckedFileOpener::open_checked`] opened.
#[derive(Debug)]
pub enum CheckedOpen<TFile> {
  Opened(TFile),
  /// The file opened is here instead: the path changed since its check.
  Moved(PathBuf),
}

#[allow(clippy::disallowed_types, reason = "definition")]
pub type CheckedFileOpenerRc<TFile> =
  ende_maybe_sync::MaybeArc<dyn CheckedFileOpener<TFile>>;

pub struct PermissionedFileFetcherOptions<TFile> {
  pub allow_remote: bool,
  pub cache_setting: CacheSetting,
  /// (Ende only.) When `None`, the tokens of `ENDE_AUTH_TOKENS`, then env
  /// files' (`ENDE_INTERNAL_ENV_FILE_AUTH_TOKENS`, see
  /// `AuthTokens::new_from_sys`). The CLI passes those with the tokens
  /// file's between them.
  pub auth_tokens: Option<AuthTokens>,
  /// (Ende only.) Reads local files fetched with permission checks where
  /// the checks resolved them. Without one, they are read by their paths.
  pub checked_opener: Option<CheckedFileOpenerRc<TFile>>,
}

/// A structure for resolving, fetching and caching source files.
#[derive(Debug)]
pub struct PermissionedFileFetcher<
  TBlobStore: BlobStore,
  TSys: PermissionedFileFetcherSys,
  THttpClient: HttpClient,
> {
  file_fetcher:
    ende_cache_dir::file_fetcher::FileFetcher<TBlobStore, TSys, THttpClient>,
  memory_files: MemoryFilesRc,
  checked_opener: Option<CheckedFileOpenerRc<TSys::File>>,
}

impl<
  TBlobStore: BlobStore,
  TSys: PermissionedFileFetcherSys,
  THttpClient: HttpClient,
> PermissionedFileFetcher<TBlobStore, TSys, THttpClient>
{
  pub fn new(
    blob_store: TBlobStore,
    http_cache: HttpCacheRc,
    http_client: THttpClient,
    memory_files: MemoryFilesRc,
    sys: TSys,
    options: PermissionedFileFetcherOptions<TSys::File>,
  ) -> Self {
    let auth_tokens = options
      .auth_tokens
      .unwrap_or_else(|| AuthTokens::new_from_sys(&sys));
    let file_fetcher = ende_cache_dir::file_fetcher::FileFetcher::new(
      blob_store,
      sys,
      http_cache,
      http_client,
      memory_files.clone(),
      ende_cache_dir::file_fetcher::FileFetcherOptions {
        allow_remote: options.allow_remote,
        cache_setting: options.cache_setting,
        auth_tokens,
      },
    );
    Self {
      file_fetcher,
      memory_files,
      checked_opener: options.checked_opener,
    }
  }

  /// (Ende only.) Whether local files fetched with permission checks are
  /// read where the checks resolved them (see [`CheckedFileOpener`]).
  pub fn reads_where_checked(&self) -> bool {
    self.checked_opener.is_some()
  }

  pub fn cache_setting(&self) -> &CacheSetting {
    self.file_fetcher.cache_setting()
  }

  #[inline(always)]
  pub async fn fetch_bypass_permissions(
    &self,
    specifier: &Url,
  ) -> Result<File, FetchError> {
    self
      .fetch_inner(specifier, None, FetchPermissionsOptionRef::AllowAll)
      .await
  }

  #[inline(always)]
  pub async fn fetch_bypass_permissions_with_maybe_auth(
    &self,
    specifier: &Url,
    maybe_auth: Option<(header::HeaderName, header::HeaderValue)>,
  ) -> Result<File, FetchError> {
    self
      .fetch_inner(specifier, maybe_auth, FetchPermissionsOptionRef::AllowAll)
      .await
  }

  /// Fetch a source file and asynchronously return it.
  #[inline(always)]
  pub async fn fetch(
    &self,
    specifier: &Url,
    permissions: &PermissionsContainer,
  ) -> Result<File, FetchError> {
    self
      .fetch_inner(
        specifier,
        None,
        FetchPermissionsOptionRef::Restricted(
          permissions,
          CheckSpecifierKind::Static,
        ),
      )
      .await
  }

  async fn fetch_inner(
    &self,
    specifier: &Url,
    maybe_auth: Option<(header::HeaderName, header::HeaderValue)>,
    permissions: FetchPermissionsOptionRef<'_>,
  ) -> Result<File, FetchError> {
    self
      .fetch_with_options(
        specifier,
        permissions,
        FetchOptions {
          local: Default::default(),
          maybe_auth,
          maybe_accept: None,
          maybe_cache_setting: None,
          project_boundary: None,
        },
      )
      .await
  }

  pub async fn fetch_with_options(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchOptions<'_>,
  ) -> Result<File, FetchError> {
    self
      .fetch_with_options_and_max_redirect(specifier, permissions, options, 10)
      .await
  }

  pub async fn fetch_with_options_and_max_redirect(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchOptions<'_>,
    max_redirect: usize,
  ) -> Result<File, FetchError> {
    let mut specifier = Cow::Borrowed(specifier);
    let mut maybe_auth = options.maybe_auth;
    for _ in 0..=max_redirect {
      match self
        .fetch_no_follow(
          &specifier,
          permissions,
          FetchNoFollowOptions {
            local: options.local.clone(),
            maybe_auth: maybe_auth.clone(),
            maybe_accept: options.maybe_accept,
            maybe_cache_setting: options.maybe_cache_setting,
            maybe_checksum: None,
            project_boundary: options.project_boundary,
          },
        )
        .await?
      {
        FileOrRedirect::File(file) => {
          return Ok(file);
        }
        FileOrRedirect::Redirect(redirect_specifier) => {
          // If we were redirected to another origin, don't send the auth header anymore.
          if redirect_specifier.origin() != specifier.origin() {
            maybe_auth = None;
          }
          specifier = Cow::Owned(redirect_specifier);
        }
      }
    }

    Err(TooManyRedirectsError(specifier.into_owned()).into())
  }

  /// Ensures the module is cached without following redirects.
  pub async fn ensure_cached_no_follow(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchNoFollowOptions<'_>,
  ) -> Result<CachedOrRedirect, FetchNoFollowError> {
    // (Ende only.) A local file is found where its check resolved it.
    if let FetchPermissionsOptionRef::Restricted(permissions, kind) =
      permissions
      && specifier.scheme() == "file"
      && let Some(opener) = &self.checked_opener
      && ende_cache_dir::file_fetcher::MemoryFiles::get(
        &*self.memory_files,
        specifier,
      )
      .is_none()
    {
      let checked = permissions.check_file_import(specifier, kind, None)?;
      open_checked_local(
        &**opener,
        specifier,
        checked,
        permissions,
        kind,
        |checked| {
          check_resolved_outside(
            specifier,
            permissions,
            options.project_boundary,
            checked,
          )
        },
      )?;
      return Ok(CachedOrRedirect::Cached);
    }
    let specifier = self.validate_fetch(specifier, permissions)?;
    self
      .file_fetcher
      .ensure_cached_no_follow(
        &specifier,
        options.into_ende_cache_dir_options(),
      )
      .await
      .map_err(|err| FetchNoFollowErrorKind::FetchNoFollow(err).into_box())
  }

  /// Fetches without following redirects.
  pub async fn fetch_no_follow(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchNoFollowOptions<'_>,
  ) -> Result<FileOrRedirect, FetchNoFollowError> {
    // (Ende only.) A local file is read where its check resolved it.
    if let FetchPermissionsOptionRef::Restricted(permissions, kind) =
      permissions
      && specifier.scheme() == "file"
      && self.checked_opener.is_some()
      && ende_cache_dir::file_fetcher::MemoryFiles::get(
        &*self.memory_files,
        specifier,
      )
      .is_none()
    {
      // As `ende_cache_dir`'s fetch_no_follow logs it (the tests use it).
      log::debug!("FileFetcher::fetch_no_follow - specifier: {}", specifier);
      let checked = permissions.check_file_import(specifier, kind, None)?;
      return self
        .fetch_checked_local(
          specifier,
          checked,
          permissions,
          kind,
          &options.local,
          options.project_boundary,
        )
        .map(FileOrRedirect::File);
    }
    let checked_specifier = self.validate_fetch(specifier, permissions)?;
    let restore_original_url =
      specifier.scheme() == "file" && checked_specifier.as_ref() != specifier;
    let mut result = self
      .file_fetcher
      .fetch_no_follow(
        &checked_specifier,
        options.into_ende_cache_dir_options(),
      )
      .await
      .map_err(|err| FetchNoFollowErrorKind::FetchNoFollow(err).into_box())?;
    if restore_original_url && let FileOrRedirect::File(file) = &mut result {
      // `check_open` may canonicalize an allowed path before it is read. Keep
      // the requested URL as the module identity so short paths and symlink
      // aliases do not become graph redirects to paths outside the allowlist.
      file.url = specifier.clone();
    }
    Ok(result)
  }

  /// (Ende only.) Reads the local file `specifier` where `checked`, its
  /// `check_file_import(specifier, kind, None)`, resolved it. If the path
  /// changed since, where it led is checked and opened once more; a second
  /// change is refused. Without an opener, it is read by its path, as
  /// before.
  ///
  /// With `boundary`, a file outside its folder also needs read access.
  /// That is checked where the path resolved before it is opened there,
  /// whatever it is (see [`check_resolved_outside`]), and again on the file
  /// opened, before it is read, whatever it is but a folder (which isn't
  /// read: a missing file, or a folder, is reported as before).
  pub fn fetch_checked_local(
    &self,
    specifier: &Url,
    checked: CheckedPathBuf,
    permissions: &PermissionsContainer,
    kind: CheckSpecifierKind,
    options: &FetchLocalOptions,
    boundary: Option<ProjectBoundary<'_>>,
  ) -> Result<File, FetchNoFollowError> {
    use ende_cache_dir::file_fetcher::FetchNoFollowErrorKind as Kind;
    let error = |kind: Kind| {
      FetchNoFollowErrorKind::FetchNoFollow(kind.into_box()).into_box()
    };
    let reading = |source: std::io::Error| {
      error(Kind::ReadingFile(
        ende_cache_dir::file_fetcher::FailedReadingLocalFileError {
          url: specifier.clone(),
          source,
        },
      ))
    };
    let Some(opener) = &self.checked_opener else {
      if let Some(boundary) = boundary
        && !permissions.reads_unrestricted()
        && !boundary.folder.contains(&checked)
      {
        check_outside(specifier, permissions, boundary)?;
      }
      return match self.file_fetcher.fetch_local(specifier, options) {
        Ok(Some(file)) => Ok(file),
        Ok(None) => Err(error(Kind::NotFound(specifier.clone()))),
        Err(err) => {
          Err(FetchNoFollowErrorKind::FetchNoFollow(err.into()).into_box())
        }
      };
    };
    let (file, checked) = open_checked_local(
      &**opener,
      specifier,
      checked,
      permissions,
      kind,
      |checked| {
        check_resolved_outside(specifier, permissions, boundary, checked)
      },
    )?;
    // What the boundary and the read go by: refused if it can't be told.
    let metadata = file.fs_file_metadata().map_err(reading)?;
    // Where reads are allowed everywhere, the boundary can't refuse.
    if let Some(boundary) = boundary
      && !metadata.file_type().is_dir()
      && !permissions.reads_unrestricted()
      && !if checked.as_checked_path().canonicalized() {
        boundary.folder.contains_resolved(&checked)
      } else {
        boundary.folder.contains(&checked)
      }
    {
      check_outside(specifier, permissions, boundary)?;
    }
    self
      .file_fetcher
      .fetch_local_opened(specifier, file, &metadata, options)
      .map_err(|err| {
        FetchNoFollowErrorKind::FetchNoFollow(err.into()).into_box()
      })
  }

  /// (Ende only.) Reads the local file `specifier` for the error printer
  /// (an external source map, or a file a map names), only if the program
  /// could read it itself: with read access, or, with `project` (the app's
  /// own code), from inside that folder, which it may import without any.
  /// Judged as written, then where the path really is
  /// ([`PermissionsContainer::query_file_import`]: queries only, so nothing
  /// prompts), and read there as [`Self::fetch_checked_local`] reads an
  /// import: if the path changed since, where it led is judged and opened
  /// once more; a second change is refused. Without an opener, it is read
  /// by its path. `None` if it may not be read, or can't be.
  pub fn fetch_local_for_source_map(
    &self,
    specifier: &Url,
    permissions: &PermissionsContainer,
    project: Option<&ProjectFolder>,
  ) -> Option<File> {
    let path = deno_path_util::url_to_file_path(specifier).ok()?;
    match permissions.query_read(Some(path.to_str()?)) {
      Ok(PermissionState::Granted) => {}
      Ok(PermissionState::Prompt)
        if project.is_some_and(|folder| folder.contains(&path)) => {}
      _ => return None,
    }
    let may_read = |moved_to: Option<PathBuf>| {
      let (checked, state) =
        permissions.query_file_import(specifier, moved_to)?;
      let readable = match state {
        PermissionState::Granted | PermissionState::GrantedPartial => true,
        PermissionState::Prompt => project.is_some_and(|folder| {
          if checked.resolved() {
            folder.contains_resolved(&checked)
          } else {
            folder.contains(&checked)
          }
        }),
        _ => false,
      };
      readable.then_some(checked)
    };
    let Some(opener) = &self.checked_opener else {
      may_read(None)?;
      return self
        .file_fetcher
        .fetch_local(specifier, &Default::default())
        .ok()
        .flatten();
    };
    let file = match opener.open_checked(&may_read(None)?.as_checked_path()) {
      Ok(CheckedOpen::Moved(real)) => {
        match opener.open_checked(&may_read(Some(real))?.as_checked_path()) {
          Ok(CheckedOpen::Opened(file)) => file,
          _ => return None,
        }
      }
      Ok(CheckedOpen::Opened(file)) => file,
      Err(_) => return None,
    };
    let metadata = file.fs_file_metadata().ok()?;
    self
      .file_fetcher
      .fetch_local_opened(specifier, file, &metadata, &Default::default())
      .ok()
  }

  fn validate_fetch<'a>(
    &self,
    specifier: &'a Url,
    permissions: FetchPermissionsOptionRef<'_>,
  ) -> Result<Cow<'a, Url>, FetchNoFollowError> {
    validate_scheme(specifier).map_err(|err| {
      FetchNoFollowErrorKind::FetchNoFollow(err.into()).into_box()
    })?;
    match permissions {
      FetchPermissionsOptionRef::AllowAll => {}
      FetchPermissionsOptionRef::RestrictedWithFileApiName(
        permissions,
        _,
        file_api_name,
      ) if specifier.scheme() == "file" => {
        let path =
          deno_path_util::url_to_file_path(specifier).map_err(|_| {
            PermissionCheckError::InvalidFilePath(specifier.clone())
          })?;
        let checked_path = permissions.check_open(
          Cow::Owned(path),
          ende_permissions::OpenAccessKind::Read,
          Some(file_api_name),
        )?;
        let checked_specifier =
          deno_path_util::url_from_file_path(&checked_path).map_err(|_| {
            PermissionCheckError::InvalidFilePath(specifier.clone())
          })?;
        return Ok(Cow::Owned(checked_specifier));
      }
      FetchPermissionsOptionRef::Restricted(permissions, kind)
      | FetchPermissionsOptionRef::RestrictedWithFileApiName(
        permissions,
        kind,
        _,
      ) => {
        permissions.check_specifier(specifier, kind)?;
      }
    }
    Ok(Cow::Borrowed(specifier))
  }

  /// A synchronous way to retrieve a source file, where if the file has already
  /// been cached in memory it will be returned, otherwise for local files will
  /// be read from disk.
  pub fn get_cached_source_or_local(
    &self,
    specifier: &Url,
  ) -> Result<Option<File>, GetCachedSourceOrLocalError> {
    if specifier.scheme() == "file" {
      Ok(
        self
          .file_fetcher
          .fetch_local(specifier, &Default::default())?,
      )
    } else {
      Ok(self.file_fetcher.fetch_cached(specifier, 10)?)
    }
  }

  pub fn fetch_cached_remote(
    &self,
    url: &Url,
    redirect_limit: i64,
  ) -> Result<Option<File>, FetchCachedError> {
    self.file_fetcher.fetch_cached(url, redirect_limit)
  }

  /// Insert a temporary module for the file fetcher.
  pub fn insert_memory_files(&self, file: File) -> Option<File> {
    self.memory_files.insert(file.url.clone(), file)
  }

  pub fn clear_memory_files(&self) {
    self.memory_files.clear();
  }
}

pub trait GraphLoaderReporter: Send + Sync {
  #[allow(
    unused_variables,
    reason = "default trait implementation ignores arguments"
  )]
  fn on_load(
    &self,
    specifier: &Url,
    loaded_from: ende_cache_dir::file_fetcher::LoadedFrom,
  ) {
  }
}

#[allow(clippy::disallowed_types, reason = "definition")]
pub type GraphLoaderReporterRc =
  ende_maybe_sync::MaybeArc<dyn GraphLoaderReporter>;

pub struct DenoGraphLoaderOptions {
  pub file_header_overrides: HashMap<Url, HashMap<String, String>>,
  pub permissions: Option<PermissionsContainer>,
  /// Uses `check_open` with this API name for dynamic local-file loads.
  pub file_permission_api_name: Option<&'static str>,
  pub reporter: Option<GraphLoaderReporterRc>,
}

#[sys_traits::auto_impl]
pub trait DenoGraphLoaderSys:
  GlobalHttpCacheSys + PermissionedFileFetcherSys + sys_traits::FsCanonicalize
{
}

/// A "wrapper" for the FileFetcher and DiskCache for the Ende CLI that provides
/// an implementation of `deno_graph::source::Loader`.
pub struct DenoGraphLoader<
  TBlobStore: BlobStore,
  TSys: DenoGraphLoaderSys,
  THttpClient: HttpClient,
> {
  file_header_overrides: HashMap<Url, HashMap<String, String>>,
  #[allow(
    clippy::disallowed_types,
    reason = "Arc is needed for source content"
  )]
  file_content_overrides: Option<HashMap<Url, std::sync::Arc<[u8]>>>,
  file_fetcher: PermissionedFileFetcherRc<TBlobStore, TSys, THttpClient>,
  global_http_cache: GlobalHttpCacheRc<TSys>,
  permissions: Option<PermissionsContainer>,
  file_permission_api_name: Option<&'static str>,
  project_folder: Option<(ProjectFolder, Vec<Url>)>,
  sys: TSys,
  cache_info_enabled: bool,
  reporter: Option<GraphLoaderReporterRc>,
}

impl<
  TBlobStore: BlobStore + 'static,
  TSys: DenoGraphLoaderSys + 'static,
  THttpClient: HttpClient + 'static,
> DenoGraphLoader<TBlobStore, TSys, THttpClient>
{
  pub fn new(
    file_fetcher: PermissionedFileFetcherRc<TBlobStore, TSys, THttpClient>,
    global_http_cache: GlobalHttpCacheRc<TSys>,
    sys: TSys,
    options: DenoGraphLoaderOptions,
  ) -> Self {
    Self {
      file_fetcher,
      global_http_cache,
      sys,
      file_header_overrides: options.file_header_overrides,
      permissions: options.permissions,
      file_permission_api_name: options.file_permission_api_name,
      project_folder: None,
      cache_info_enabled: false,
      reporter: options.reporter,
      file_content_overrides: Default::default(),
    }
  }

  #[allow(
    clippy::disallowed_types,
    reason = "Arc is needed for source content"
  )]
  pub fn set_file_content_overrides(
    &mut self,
    overrides: HashMap<Url, std::sync::Arc<[u8]>>,
  ) {
    self.file_content_overrides = Some(overrides);
  }

  /// (Ende only.) For a graph of code about to run: a static import of a
  /// local file outside `folder`, code or data, needs read access, as a
  /// dynamic one does, unless the file is one of `entry_points` (named on
  /// the command line). For lint plugins, any local file must also be code
  /// by extension (`ProjectFolder::lint_plugin_code_error`).
  pub fn set_project_folder(
    &mut self,
    folder: ProjectFolder,
    entry_points: Vec<Url>,
  ) {
    self.project_folder = Some((folder, entry_points));
  }

  pub fn insert_file_header_override(
    &mut self,
    specifier: Url,
    headers: HashMap<String, String>,
  ) {
    self.file_header_overrides.insert(specifier, headers);
  }

  /// The cache information takes a bit of time to fetch and it's
  /// not always necessary. It should only be enabled for ende info.
  pub fn enable_loading_cache_info(&mut self) {
    self.cache_info_enabled = true;
  }

  /// Only use this for `ende info`.
  fn get_local_path(&self, specifier: &Url) -> Option<PathBuf> {
    // TODO(@kitsonk) fix when deno_graph does not query cache for synthetic
    // modules
    if specifier.scheme() == "flags" {
      None
    } else if specifier.scheme() == "file" {
      deno_path_util::url_to_file_path(specifier).ok()
    } else {
      self.global_http_cache.local_path_for_url(specifier).ok()
    }
  }

  fn load_or_cache<TStrategy: LoadOrCacheStrategy + 'static>(
    &self,
    strategy: TStrategy,
    specifier: Url,
    options: deno_graph::source::LoadOptions,
  ) -> LocalBoxFuture<
    'static,
    Result<Option<TStrategy::Response>, deno_graph::source::LoadError>,
  > {
    let file_fetcher = self.file_fetcher.clone();
    let permissions = self.permissions.clone();
    let file_permission_api_name = self.file_permission_api_name;
    let is_statically_analyzable = !options.was_dynamic_root;
    let project_folder = self.project_folder.clone();
    let sys = self.sys.clone();

    async move {
      // (Ende only.) Before the entry-point exemption: a plugin the config
      // names is held to it too.
      if let Some((project_folder, _)) = &project_folder
        && specifier.scheme() == "file"
        && let Ok(path) = deno_path_util::url_to_file_path(&specifier)
        && let Some(message) = project_folder.lint_plugin_code_error(&path)
      {
        return Err(load_error(JsErrorBox::new("NotCapable", message)));
      }
      let outside_needs_read = is_statically_analyzable
        && permissions.is_some()
        && project_folder
          .as_ref()
          .is_some_and(|(_, entry_points)| !entry_points.contains(&specifier));
      // A local file read where its check resolved it is checked there (see
      // `ProjectBoundary`); anything else by its path, first.
      let boundary_on_read = outside_needs_read
        && file_permission_api_name.is_none()
        && strategy.checks_boundary_on_read();
      if outside_needs_read
        && !boundary_on_read
        && let (Some(permissions), Some((project_folder, _))) =
          (&permissions, &project_folder)
        && let Err(err) =
          check_outside_project(&sys, permissions, project_folder, &specifier)
      {
        return Err(load_error(JsErrorBox::from_err(err)));
      }
      let maybe_cache_setting = match options.cache_setting {
        LoaderCacheSetting::Use => None,
        LoaderCacheSetting::Reload => {
          if matches!(file_fetcher.cache_setting(), CacheSetting::Only) {
            return Err(load_error(JsErrorBox::generic(
              "Could not resolve version constraint using only cached data. Try running again without --cached-only"
            )));
          } else {
            Some(CacheSetting::ReloadAll)
          }
        }
        LoaderCacheSetting::Only => Some(CacheSetting::Only),
      };
      let result = strategy
        .handle_fetch_or_cache_no_follow(
          &specifier,
          match (&permissions, file_permission_api_name) {
            (Some(permissions), file_permission_api_name) => {
              let kind = if is_statically_analyzable {
                CheckSpecifierKind::Static
              } else {
                CheckSpecifierKind::Dynamic
              };
              match file_permission_api_name {
                Some(api_name) => {
                  FetchPermissionsOptionRef::RestrictedWithFileApiName(
                    permissions,
                    kind,
                    api_name,
                  )
                }
                None => {
                  FetchPermissionsOptionRef::Restricted(permissions, kind)
                }
              }
            }
            (None, _) => FetchPermissionsOptionRef::AllowAll,
          },
          FetchNoFollowOptions {
            local: FetchLocalOptions {
              // only include the mtime in dynamic branches because we only
              // need to know about it then in order to tell whether to reload
              // or not
              include_mtime: options.in_dynamic_branch,
            },
            maybe_auth: None,
            maybe_accept: None,
            maybe_cache_setting: maybe_cache_setting.as_ref(),
            maybe_checksum: options.maybe_checksum.as_ref(),
            project_boundary: project_folder
              .as_ref()
              .filter(|_| boundary_on_read)
              .map(|(folder, _)| ProjectBoundary {
                folder,
                how: "is imported",
              }),
          },
        )
        .await;
      match result {
        Ok(response) => Ok(Some(response)),
        Err(err) => {
          let err = err.into_kind();
          match err {
            FetchNoFollowErrorKind::FetchNoFollow(err) => {
              use ende_cache_dir::file_fetcher::FetchNoFollowErrorKind::*;
              let err = err.into_kind();
              match err {
                NotFound(_) => Ok(None),
                UrlToFilePath { .. }
                | ReadingBlobUrl { .. }
                | ReadingFile { .. }
                | UnsupportedDirImport { .. }
                | FetchingRemote { .. }
                | ClientError { .. }
                | NoRemote { .. }
                | DataUrlDecode { .. }
                | RedirectResolution { .. }
                | CacheRead { .. }
                | CacheSave { .. }
                | UnsupportedScheme { .. }
                | RedirectHeaderParse { .. }
                | UnexpectedNotModified { .. }
                | InvalidHeader { .. } => Err(load_error(JsErrorBox::from_err(err))),
                NotCached { .. } => {
                  if options.cache_setting == LoaderCacheSetting::Only {
                    Ok(None)
                  } else {
                    Err(load_error(JsErrorBox::from_err(err)))
                  }
                }
                ChecksumIntegrity(err) => {
                  // convert to the equivalent deno_graph error so that it
                  // enhances it if this is passed to deno_graph
                  Err(deno_graph::source::LoadError::ChecksumIntegrity(
                    deno_graph::source::ChecksumIntegrityError {
                      actual: err.actual,
                      expected: err.expected,
                    },
                  ))
                }
              }
            }
            FetchNoFollowErrorKind::PermissionCheck(permission_check_error) => {
              Err(load_error(JsErrorBox::from_err(permission_check_error)))
            }
          }
        }
      }
    }
    .boxed_local()
  }
}

impl<
  TBlobStore: BlobStore + 'static,
  TSys: DenoGraphLoaderSys + 'static,
  THttpClient: HttpClient + 'static,
> Loader for DenoGraphLoader<TBlobStore, TSys, THttpClient>
{
  fn cache_info_enabled(&self) -> bool {
    self.cache_info_enabled
  }

  fn get_cache_info(&self, specifier: &Url) -> Option<CacheInfo> {
    let local = self.get_local_path(specifier)?;
    if self.sys.fs_is_file_no_err(&local) {
      Some(CacheInfo { local: Some(local) })
    } else {
      None
    }
  }

  fn load(
    &self,
    specifier: &Url,
    options: deno_graph::source::LoadOptions,
  ) -> LoadFuture {
    let specifier = Cow::Borrowed(specifier);

    if !matches!(
      specifier.scheme(),
      "file" | "http" | "https" | "blob" | "data"
    ) {
      return Box::pin(std::future::ready(Ok(Some(
        deno_graph::source::LoadResponse::External {
          specifier: specifier.into_owned(),
        },
      ))));
    }
    if let Some(overrides) = &self.file_content_overrides
      && let Some(content) = overrides.get(&specifier)
    {
      return std::future::ready(Ok(Some(LoadResponse::Module {
        content: content.clone(),
        mtime: None,
        maybe_headers: self.file_header_overrides.get(&specifier).cloned(),
        specifier: specifier.into_owned(),
      })))
      .boxed_local();
    }

    self.load_or_cache(
      LoadStrategy {
        file_fetcher: self.file_fetcher.clone(),
        file_header_overrides: self.file_header_overrides.clone(),
        reporter: self.reporter.clone(),
      },
      specifier.into_owned(),
      options,
    )
  }

  fn ensure_cached(
    &self,
    specifier: &Url,
    options: deno_graph::source::LoadOptions,
  ) -> deno_graph::source::EnsureCachedFuture {
    if let Some(overrides) = &self.file_content_overrides
      && overrides.contains_key(specifier)
    {
      return std::future::ready(Ok(Some(
        deno_graph::source::CacheResponse::Cached,
      )))
      .boxed_local();
    }

    self.load_or_cache(
      CacheStrategy {
        file_fetcher: self.file_fetcher.clone(),
      },
      specifier.clone(),
      options,
    )
  }
}

#[async_trait::async_trait(?Send)]
trait LoadOrCacheStrategy {
  type Response;

  /// Whether a fetch checks a [`ProjectBoundary`] given to it.
  fn checks_boundary_on_read(&self) -> bool {
    false
  }

  async fn handle_fetch_or_cache_no_follow(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchNoFollowOptions<'_>,
  ) -> Result<Self::Response, FetchNoFollowError>;
}

struct LoadStrategy<
  TBlobStore: BlobStore,
  TSys: DenoGraphLoaderSys,
  THttpClient: HttpClient,
> {
  file_fetcher: PermissionedFileFetcherRc<TBlobStore, TSys, THttpClient>,
  file_header_overrides: HashMap<Url, HashMap<String, String>>,
  reporter: Option<GraphLoaderReporterRc>,
}

#[async_trait::async_trait(?Send)]
impl<TBlobStore: BlobStore, TSys: DenoGraphLoaderSys, THttpClient: HttpClient>
  LoadOrCacheStrategy for LoadStrategy<TBlobStore, TSys, THttpClient>
{
  type Response = deno_graph::source::LoadResponse;

  fn checks_boundary_on_read(&self) -> bool {
    self.file_fetcher.reads_where_checked()
  }

  async fn handle_fetch_or_cache_no_follow(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchNoFollowOptions<'_>,
  ) -> Result<deno_graph::source::LoadResponse, FetchNoFollowError> {
    self
      .file_fetcher
      .fetch_no_follow(specifier, permissions, options)
      .await
      .map(|file_or_redirect| match file_or_redirect {
        FileOrRedirect::File(file) => {
          let maybe_headers = match (
            file.maybe_headers,
            self.file_header_overrides.get(specifier),
          ) {
            (Some(headers), Some(overrides)) => {
              Some(headers.into_iter().chain(overrides.clone()).collect())
            }
            (Some(headers), None) => Some(headers),
            (None, Some(overrides)) => Some(overrides.clone()),
            (None, None) => None,
          };
          if let Some(reporter) = &self.reporter {
            reporter.on_load(specifier, file.loaded_from);
          }
          LoadResponse::Module {
            specifier: file.url,
            maybe_headers,
            mtime: file.mtime,
            content: file.source,
          }
        }
        FileOrRedirect::Redirect(redirect_specifier) => {
          LoadResponse::Redirect {
            specifier: redirect_specifier,
          }
        }
      })
  }
}

struct CacheStrategy<
  TBlobStore: BlobStore,
  TSys: DenoGraphLoaderSys,
  THttpClient: HttpClient,
> {
  file_fetcher: PermissionedFileFetcherRc<TBlobStore, TSys, THttpClient>,
}

#[async_trait::async_trait(?Send)]
impl<TBlobStore: BlobStore, TSys: DenoGraphLoaderSys, THttpClient: HttpClient>
  LoadOrCacheStrategy for CacheStrategy<TBlobStore, TSys, THttpClient>
{
  type Response = deno_graph::source::CacheResponse;

  fn checks_boundary_on_read(&self) -> bool {
    self.file_fetcher.reads_where_checked()
  }

  async fn handle_fetch_or_cache_no_follow(
    &self,
    specifier: &Url,
    permissions: FetchPermissionsOptionRef<'_>,
    options: FetchNoFollowOptions<'_>,
  ) -> Result<deno_graph::source::CacheResponse, FetchNoFollowError> {
    self
      .file_fetcher
      .ensure_cached_no_follow(specifier, permissions, options)
      .await
      .map(|cached_or_redirect| match cached_or_redirect {
        CachedOrRedirect::Cached => deno_graph::source::CacheResponse::Cached,
        CachedOrRedirect::Redirect(url) => {
          deno_graph::source::CacheResponse::Redirect { specifier: url }
        }
      })
  }
}

/// (Ende only.) Checks `specifier`, a local file outside `boundary`'s
/// folder, as an import from outside the project folder.
fn check_outside(
  specifier: &Url,
  permissions: &PermissionsContainer,
  boundary: ProjectBoundary<'_>,
) -> Result<(), PermissionCheckError> {
  permissions.check_import_outside_project(specifier, || {
    let path = deno_path_util::url_to_file_path(specifier)
      .unwrap_or_else(|_| PathBuf::from(specifier.path()));
    boundary.folder.outside_message(&path, boundary.how)
  })
}

/// (Ende only.) With `boundary`, checks `specifier`, resolved to `checked`
/// (by `check_file_import`), as an import from outside the folder if that
/// is where it is: before anything is opened there, whatever it is, so a
/// FIFO or a device outside the folder isn't opened without read access. A
/// path that didn't resolve (a missing file) is left to the open, to be
/// reported as missing (and checked on the file opened, if one appears).
fn check_resolved_outside(
  specifier: &Url,
  permissions: &PermissionsContainer,
  boundary: Option<ProjectBoundary<'_>>,
  checked: &CheckedPathBuf,
) -> Result<(), FetchNoFollowError> {
  if let Some(boundary) = boundary
    && checked.resolved()
    && !permissions.reads_unrestricted()
    && !boundary.folder.contains_resolved(checked)
  {
    check_outside(specifier, permissions, boundary)?;
  }
  Ok(())
}

/// (Ende only.) Opens the local file `specifier` with `opener` where
/// `checked`, its `check_file_import(specifier, kind, None)`, resolved it,
/// once `before_open` accepts that path. If the path changed since, where it
/// led is checked (and accepted) and opened once more; a second change is
/// refused. The file, and where it was opened.
fn open_checked_local<TFile>(
  opener: &dyn CheckedFileOpener<TFile>,
  specifier: &Url,
  checked: CheckedPathBuf,
  permissions: &PermissionsContainer,
  kind: CheckSpecifierKind,
  before_open: impl Fn(&CheckedPathBuf) -> Result<(), FetchNoFollowError>,
) -> Result<(TFile, CheckedPathBuf), FetchNoFollowError> {
  use ende_cache_dir::file_fetcher::FetchNoFollowErrorKind as Kind;
  let error = |kind: Kind| {
    FetchNoFollowErrorKind::FetchNoFollow(kind.into_box()).into_box()
  };
  let reading = |source: std::io::Error| {
    error(Kind::ReadingFile(
      ende_cache_dir::file_fetcher::FailedReadingLocalFileError {
        url: specifier.clone(),
        source,
      },
    ))
  };
  before_open(&checked)?;
  let (opened, checked) = match opener.open_checked(&checked.as_checked_path())
  {
    Ok(CheckedOpen::Moved(real)) => {
      let checked =
        permissions.check_file_import(specifier, kind, Some(real))?;
      before_open(&checked)?;
      let opened = opener.open_checked(&checked.as_checked_path());
      (opened, checked)
    }
    opened => (opened, checked),
  };
  let file = match opened {
    Ok(CheckedOpen::Opened(file)) => file,
    Ok(CheckedOpen::Moved(_)) => {
      return Err(reading(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "the path changed while it was being opened",
      )));
    }
    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
      return Err(error(Kind::NotFound(specifier.clone())));
    }
    Err(err) if err.kind() == std::io::ErrorKind::IsADirectory => {
      return Err(error(Kind::UnsupportedDirImport(
        ende_cache_dir::file_fetcher::UnsupportedDirImportError {
          url: specifier.clone(),
        },
      )));
    }
    Err(source) => return Err(reading(source)),
  };
  Ok((file, checked))
}

/// (Ende only.) See `DenoGraphLoader::set_project_folder`.
fn check_outside_project(
  sys: &impl sys_traits::FsMetadata,
  permissions: &PermissionsContainer,
  project_folder: &ProjectFolder,
  specifier: &Url,
) -> Result<(), PermissionCheckError> {
  if specifier.scheme() != "file" {
    return Ok(());
  }
  let Ok(path) = deno_path_util::url_to_file_path(specifier) else {
    return Ok(());
  };
  // A missing file reveals nothing, and is reported as missing.
  if !sys.fs_is_file_no_err(&path) || project_folder.contains(&path) {
    return Ok(());
  }
  permissions.check_import_outside_project(specifier, || {
    project_folder.outside_message(&path, "is imported")
  })
}

fn load_error(err: JsErrorBox) -> deno_graph::source::LoadError {
  #[allow(clippy::disallowed_types, reason = "deno_graph requires an Arc")]
  let err = std::sync::Arc::new(err);
  deno_graph::source::LoadError::Other(err)
}

fn validate_scheme(specifier: &Url) -> Result<(), UnsupportedSchemeError> {
  match ende_cache_dir::file_fetcher::is_valid_scheme(specifier.scheme()) {
    true => Ok(()),
    false => Err(UnsupportedSchemeError {
      scheme: specifier.scheme().to_string(),
      url: specifier.clone(),
    }),
  }
}

#[cfg(test)]
mod test {
  use std::collections::HashMap;
  use std::path::Path;
  use std::path::PathBuf;

  use deno_graph::source::CacheSetting as LoaderCacheSetting;
  use deno_graph::source::LoadResponse;
  use deno_graph::source::Loader;
  use ende_cache_dir::file_fetcher::CacheSetting;
  use ende_cache_dir::file_fetcher::NullBlobStore;
  use ende_cache_dir::file_fetcher::SendError;
  use ende_cache_dir::file_fetcher::SendResponse;
  use sys_traits::impls::InMemorySys;
  use url::Url;

  use super::*;
  use crate::factory::ConfigDiscoveryOption;
  use crate::factory::WorkspaceFactory;
  use crate::factory::WorkspaceFactoryOptions;

  #[derive(Debug)]
  struct TestHttpClient;

  #[async_trait::async_trait(?Send)]
  impl ende_cache_dir::file_fetcher::HttpClient for TestHttpClient {
    async fn send_no_follow(
      &self,
      _url: &Url,
      _headers: http::HeaderMap,
    ) -> Result<SendResponse, SendError> {
      Err(SendError::NotFound)
    }
  }

  fn create_test_loader(
    sys: InMemorySys,
  ) -> DenoGraphLoader<NullBlobStore, InMemorySys, TestHttpClient> {
    let cwd = get_cwd();
    let factory = WorkspaceFactory::new(
      sys.clone(),
      cwd.join("project"),
      WorkspaceFactoryOptions {
        maybe_custom_ende_dir_root: Some(cwd.join("deno_dir")),
        config_discovery: ConfigDiscoveryOption::Disabled,
        ..Default::default()
      },
    );
    let global_http_cache = factory.global_http_cache().unwrap().clone();
    let memory_files =
      ende_maybe_sync::new_rc(crate::loader::MemoryFiles::default());
    let file_fetcher = ende_maybe_sync::new_rc(PermissionedFileFetcher::new(
      NullBlobStore,
      ende_maybe_sync::new_rc(ende_cache_dir::GlobalOrLocalHttpCache::from(
        global_http_cache.clone(),
      )),
      TestHttpClient,
      memory_files,
      sys.clone(),
      PermissionedFileFetcherOptions {
        allow_remote: false,
        cache_setting: CacheSetting::Use,
        auth_tokens: None,
        checked_opener: None,
      },
    ));
    DenoGraphLoader::new(
      file_fetcher,
      global_http_cache,
      sys,
      DenoGraphLoaderOptions {
        file_header_overrides: HashMap::new(),
        permissions: None,
        file_permission_api_name: None,
        reporter: None,
      },
    )
  }

  fn load_options() -> deno_graph::source::LoadOptions {
    deno_graph::source::LoadOptions {
      in_dynamic_branch: false,
      was_dynamic_root: false,
      cache_setting: LoaderCacheSetting::Use,
      maybe_checksum: None,
    }
  }

  #[test]
  fn file_content_overrides_load_returns_overridden_content() {
    let cwd = get_cwd();
    let sys = InMemorySys::new_with_cwd(&cwd);
    let mut loader = create_test_loader(sys);

    let specifier =
      deno_path_util::url_from_file_path(&cwd.join("test.ts")).unwrap();
    let content = b"console.log('hello')".as_slice().into();
    let mut overrides = HashMap::new();
    overrides.insert(specifier.clone(), content);
    loader.set_file_content_overrides(overrides);

    let mut pool = futures::executor::LocalPool::new();
    let result = pool
      .run_until(loader.load(&specifier, load_options()))
      .unwrap();

    match result {
      Some(LoadResponse::Module {
        content: loaded_content,
        specifier: loaded_specifier,
        mtime,
        maybe_headers,
      }) => {
        assert_eq!(loaded_specifier, specifier);
        assert_eq!(&*loaded_content, b"console.log('hello')");
        assert!(mtime.is_none());
        assert!(maybe_headers.is_none());
      }
      other => panic!("expected Module response, got {:?}", other),
    }
  }

  #[test]
  fn file_content_overrides_load_includes_header_overrides() {
    let cwd = get_cwd();
    let sys = InMemorySys::new_with_cwd(&cwd);
    let mut loader = create_test_loader(sys);

    let specifier =
      deno_path_util::url_from_file_path(&cwd.join("test.ts")).unwrap();
    let content = b"export {}".as_slice().into();
    let mut overrides = HashMap::new();
    overrides.insert(specifier.clone(), content);
    loader.set_file_content_overrides(overrides);

    let mut headers = HashMap::new();
    headers.insert(
      "content-type".to_string(),
      "application/typescript".to_string(),
    );
    loader.insert_file_header_override(specifier.clone(), headers);

    let mut pool = futures::executor::LocalPool::new();
    let result = pool
      .run_until(loader.load(&specifier, load_options()))
      .unwrap();

    match result {
      Some(LoadResponse::Module { maybe_headers, .. }) => {
        let h = maybe_headers.unwrap();
        assert_eq!(h.get("content-type").unwrap(), "application/typescript");
      }
      other => panic!("expected Module response, got {:?}", other),
    }
  }

  #[test]
  fn file_content_overrides_ensure_cached_returns_cached() {
    let cwd = get_cwd();
    let sys = InMemorySys::new_with_cwd(&cwd);
    let mut loader = create_test_loader(sys);

    let specifier =
      deno_path_util::url_from_file_path(&cwd.join("test.ts")).unwrap();
    let content = b"export {}".as_slice().into();
    let mut overrides = HashMap::new();
    overrides.insert(specifier.clone(), content);
    loader.set_file_content_overrides(overrides);

    let mut pool = futures::executor::LocalPool::new();
    let result = pool
      .run_until(loader.ensure_cached(&specifier, load_options()))
      .unwrap();

    assert!(matches!(
      result,
      Some(deno_graph::source::CacheResponse::Cached)
    ));
  }

  fn get_cwd() -> PathBuf {
    if cfg!(windows) {
      PathBuf::from("K:\\folder\\")
    } else {
      PathBuf::from("/")
    }
  }

  /// (Ende only.) Its first `moves` opens report the file is at `to`
  /// instead; the others open the path given, or `instead` (a file that
  /// appeared there after the check).
  #[derive(Debug)]
  struct MovingOpener {
    to: PathBuf,
    moves: usize,
    instead: Option<PathBuf>,
    opened: parking_lot::Mutex<Vec<PathBuf>>,
  }

  impl CheckedFileOpener<sys_traits::impls::RealFsFile> for MovingOpener {
    fn open_checked(
      &self,
      path: &CheckedPath,
    ) -> std::io::Result<CheckedOpen<sys_traits::impls::RealFsFile>> {
      let mut opened = self.opened.lock();
      opened.push(path.to_path_buf());
      if opened.len() <= self.moves {
        return Ok(CheckedOpen::Moved(self.to.clone()));
      }
      #[allow(clippy::disallowed_methods, reason = "test")]
      let file = std::fs::File::open(self.instead.as_deref().unwrap_or(path))?;
      Ok(CheckedOpen::Opened(
        sys_traits::impls::RealFsFile::from_raw(file),
      ))
    }
  }

  /// Reads `d/x/f.json` (inside the readable `d`) with `--deny-read=d/secret`
  /// through a fetcher whose opener reports the file moved to `to` (a path
  /// under `d`) `moves` times. What it read, and the paths it opened.
  ///
  /// With `project`, it is a static import with no read access anywhere
  /// instead, `d` being the project folder, and `to` is a path next to `d`.
  fn read_moving(
    to: &str,
    moves: usize,
    project: bool,
  ) -> (Result<File, FetchNoFollowError>, Vec<PathBuf>) {
    with_moving(
      to,
      moves,
      project,
      false,
      None,
      |fetcher, specifier, read| {
        let result = futures::executor::LocalPool::new().run_until(
          fetcher.fetch_no_follow(
            specifier,
            FetchPermissionsOptionRef::Restricted(read.permissions, read.kind),
            FetchNoFollowOptions {
              local: Default::default(),
              maybe_auth: None,
              maybe_accept: None,
              maybe_cache_setting: None,
              maybe_checksum: None,
              project_boundary: read.boundary,
            },
          ),
        );
        result.map(|file| match file {
          FileOrRedirect::File(file) => {
            assert_eq!(&file.url, specifier);
            file
          }
          FileOrRedirect::Redirect(url) => panic!("redirected to {url}"),
        })
      },
    )
  }

  /// As [`read_moving`], reading for the error printer, with prompts on:
  /// none may be shown (see [`CountingPrompter`]).
  fn read_moving_for_source_map(
    to: &str,
    moves: usize,
    project: bool,
  ) -> (Option<File>, Vec<PathBuf>) {
    ende_permissions::prompter::set_prompter(Box::new(CountingPrompter));
    let result = with_moving(
      to,
      moves,
      project,
      true,
      None,
      |fetcher, specifier, read| {
        fetcher.fetch_local_for_source_map(
          specifier,
          read.permissions,
          read.boundary.map(|boundary| boundary.folder),
        )
      },
    );
    assert_eq!(PROMPTS.load(std::sync::atomic::Ordering::SeqCst), 0);
    result
  }

  /// As [`read_moving`], finding the file as deno_graph does a text or
  /// bytes import (`ensure_cached`).
  fn ensure_moving(
    to: &str,
    moves: usize,
    project: bool,
  ) -> (Result<CachedOrRedirect, FetchNoFollowError>, Vec<PathBuf>) {
    with_moving(
      to,
      moves,
      project,
      false,
      None,
      |fetcher, specifier, read| {
        futures::executor::LocalPool::new().run_until(
          fetcher.ensure_cached_no_follow(
            specifier,
            FetchPermissionsOptionRef::Restricted(read.permissions, read.kind),
            FetchNoFollowOptions {
              local: Default::default(),
              maybe_auth: None,
              maybe_accept: None,
              maybe_cache_setting: None,
              maybe_checksum: None,
              project_boundary: read.boundary,
            },
          ),
        )
      },
    )
  }

  /// Prompts shown by [`CountingPrompter`], in any test.
  static PROMPTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

  /// Counts its prompts and refuses them.
  struct CountingPrompter;

  impl ende_permissions::prompter::PermissionPrompter for CountingPrompter {
    fn prompt(
      &mut self,
      _message: &str,
      _name: &str,
      _api_name: Option<&str>,
      _is_unary: bool,
      _get_stack: Option<ende_permissions::prompter::GetFormattedStackFn>,
    ) -> ende_permissions::prompter::PromptResponse {
      PROMPTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
      ende_permissions::prompter::PromptResponse::Deny
    }
  }

  /// How [`with_moving`] has `d/x/f.json` read.
  struct MovingRead<'a> {
    permissions: &'a PermissionsContainer,
    kind: CheckSpecifierKind,
    boundary: Option<ProjectBoundary<'a>>,
  }

  /// Sets up [`read_moving`]'s files, fetcher and permissions, and runs
  /// `read` on them. What it returned, and the paths opened.
  #[allow(
    clippy::disallowed_types,
    reason = "PermissionsContainer takes a std Arc"
  )]
  fn with_moving<T>(
    to: &str,
    moves: usize,
    project: bool,
    prompt: bool,
    instead: Option<&Path>,
    read: impl FnOnce(
      &PermissionedFileFetcher<
        NullBlobStore,
        sys_traits::impls::RealSys,
        TestHttpClient,
      >,
      &Url,
      MovingRead<'_>,
    ) -> T,
  ) -> (T, Vec<PathBuf>) {
    use ende_permissions::Permissions;
    use ende_permissions::PermissionsOptions;
    use ende_permissions::RuntimePermissionDescriptorParser;
    use sys_traits::impls::RealSys;

    let temp_dir = test_util::TempDir::new();
    let root = temp_dir.path().canonicalize();
    let d = root.join("d");
    d.join("x").create_dir_all();
    d.join("secret").create_dir_all();
    d.join("x").join("f.json").write(r#""public""#);
    d.join("x").join("g.json").write(r#""moved""#);
    d.join("secret").join("f.json").write(r#""SECRET""#);
    root.join("outside").create_dir_all();
    root.join("outside").join("f.json").write(r#""SECRET""#);
    let opener = ende_maybe_sync::new_rc(MovingOpener {
      to: if project { root.join(to) } else { d.join(to) }.to_path_buf(),
      moves,
      instead: instead.map(Path::to_path_buf),
      opened: Default::default(),
    });
    let fetcher = PermissionedFileFetcher::new(
      NullBlobStore,
      ende_maybe_sync::new_rc(ende_cache_dir::GlobalOrLocalHttpCache::from(
        ende_maybe_sync::new_rc(ende_cache_dir::GlobalHttpCache::new(
          RealSys,
          root.join("cache").to_path_buf(),
        )),
      )),
      TestHttpClient,
      ende_maybe_sync::new_rc(crate::loader::MemoryFiles::default()),
      RealSys,
      PermissionedFileFetcherOptions {
        allow_remote: false,
        cache_setting: CacheSetting::Use,
        auth_tokens: None,
        checked_opener: Some(opener.clone()),
      },
    );
    let parser =
      std::sync::Arc::new(RuntimePermissionDescriptorParser::new(RealSys));
    let permissions = PermissionsContainer::new(
      parser.clone(),
      Permissions::from_options(
        parser.as_ref(),
        &if project {
          PermissionsOptions {
            prompt,
            ..Default::default()
          }
        } else {
          PermissionsOptions {
            allow_read: Some(vec![d.to_string()]),
            deny_read: Some(vec![d.join("secret").to_string()]),
            prompt,
            ..Default::default()
          }
        },
      )
      .unwrap(),
    );
    let folder = ProjectFolder::new(d.as_path(), None);
    let specifier = d.join("x").join("f.json").url_file();
    let result = read(
      &fetcher,
      &specifier,
      MovingRead {
        permissions: &permissions,
        kind: if project {
          CheckSpecifierKind::Static
        } else {
          CheckSpecifierKind::Dynamic
        },
        boundary: project.then_some(ProjectBoundary {
          folder: &folder,
          how: "is imported",
        }),
      },
    );
    let opened = opener.opened.lock().clone();
    (result, opened)
  }

  #[test]
  fn checked_local_read_opens_where_the_check_resolved() {
    let (result, opened) = read_moving("x/g.json", 0, false);
    assert_eq!(&*result.unwrap().source, br#""public""#);
    assert_eq!(opened.len(), 1);
    assert!(opened[0].ends_with("d/x/f.json"), "{opened:?}");
  }

  #[test]
  fn checked_local_read_moved_into_a_denied_folder_is_refused() {
    let (result, opened) = read_moving("secret/f.json", 1, false);
    let err = result.unwrap_err();
    assert!(
      matches!(err.as_kind(), FetchNoFollowErrorKind::PermissionCheck(_)),
      "{err:?}"
    );
    // Named as imported, not where it led.
    let message = err.to_string();
    assert!(
      message.contains("f.json") && !message.contains("secret"),
      "{message}"
    );
    // Not opened again there.
    assert_eq!(opened.len(), 1);
  }

  #[test]
  fn checked_local_read_moved_to_an_allowed_place_is_read_there() {
    let (result, opened) = read_moving("x/g.json", 1, false);
    assert_eq!(&*result.unwrap().source, br#""moved""#);
    assert_eq!(opened.len(), 2);
    assert!(opened[1].ends_with("d/x/g.json"), "{opened:?}");
  }

  #[test]
  fn checked_local_read_inside_the_project_needs_no_read_access() {
    let (result, opened) = read_moving("d/x/g.json", 1, true);
    assert_eq!(&*result.unwrap().source, br#""moved""#);
    assert_eq!(opened.len(), 2);
  }

  #[test]
  fn checked_local_read_moved_out_of_the_project_is_refused() {
    let (result, opened) = read_moving("outside/f.json", 1, true);
    let err = result.unwrap_err();
    assert!(
      matches!(err.as_kind(), FetchNoFollowErrorKind::PermissionCheck(_)),
      "{err:?}"
    );
    assert!(err.to_string().contains("outside the project"), "{err}");
    // Checked where it led before it is opened there.
    assert_eq!(opened.len(), 1);
  }

  /// A missing file outside the project isn't judged before the open (it
  /// is reported as missing); what appears there before the open (here a
  /// device, as a FIFO would be) is judged on the file opened.
  #[cfg(unix)]
  #[test]
  fn checked_local_read_of_what_appeared_outside_the_project_is_refused() {
    let ((result, specifier), opened) = with_moving(
      "x/g.json",
      0,
      true,
      false,
      Some(Path::new("/dev/null")),
      |fetcher, specifier, read| {
        let specifier = specifier.join("../../outside/missing.json").unwrap();
        let result = futures::executor::LocalPool::new().run_until(
          fetcher.fetch_no_follow(
            &specifier,
            FetchPermissionsOptionRef::Restricted(read.permissions, read.kind),
            FetchNoFollowOptions {
              local: Default::default(),
              maybe_auth: None,
              maybe_accept: None,
              maybe_cache_setting: None,
              maybe_checksum: None,
              project_boundary: read.boundary,
            },
          ),
        );
        (result, specifier)
      },
    );
    assert!(specifier.path().ends_with("/outside/missing.json"));
    assert_eq!(opened.len(), 1);
    let err = result.unwrap_err();
    assert!(err.to_string().contains("outside the project"), "{err}");
  }

  #[test]
  fn checked_local_read_moved_twice_is_refused() {
    let (result, opened) = read_moving("x/g.json", 2, false);
    let err = result.unwrap_err();
    assert!(
      err.to_string().contains("Import")
        && format!("{err:?}").contains("changed while it was being opened"),
      "{err:?}"
    );
    assert_eq!(opened.len(), 2);
  }

  #[test]
  fn source_map_read_opens_where_the_check_resolved() {
    let (file, opened) = read_moving_for_source_map("x/g.json", 0, false);
    assert_eq!(&*file.unwrap().source, br#""public""#);
    assert_eq!(opened.len(), 1);
    assert!(opened[0].ends_with("d/x/f.json"), "{opened:?}");
  }

  #[test]
  fn source_map_read_moved_into_a_denied_folder_is_refused() {
    let (file, opened) = read_moving_for_source_map("secret/f.json", 1, false);
    assert!(file.is_none());
    // Not opened again there.
    assert_eq!(opened.len(), 1);
  }

  #[test]
  fn source_map_read_moved_to_an_allowed_place_is_read_there() {
    let (file, opened) = read_moving_for_source_map("x/g.json", 1, false);
    assert_eq!(&*file.unwrap().source, br#""moved""#);
    assert_eq!(opened.len(), 2);
    assert!(opened[1].ends_with("d/x/g.json"), "{opened:?}");
  }

  #[test]
  fn source_map_read_inside_the_project_needs_no_read_access() {
    let (file, opened) = read_moving_for_source_map("d/x/g.json", 1, true);
    assert_eq!(&*file.unwrap().source, br#""moved""#);
    assert_eq!(opened.len(), 2);
  }

  #[test]
  fn source_map_read_moved_out_of_the_project_is_refused() {
    let (file, opened) = read_moving_for_source_map("outside/f.json", 1, true);
    assert!(file.is_none());
    // Judged before it is opened there.
    assert_eq!(opened.len(), 1);
  }

  #[test]
  fn source_map_read_moved_within_the_project_is_read_there() {
    let (file, opened) = read_moving_for_source_map("d/x/g.json", 1, true);
    assert_eq!(&*file.unwrap().source, br#""moved""#);
    assert_eq!(opened.len(), 2);
    assert!(opened[1].ends_with("d/x/g.json"), "{opened:?}");
  }

  #[test]
  fn ensure_cached_opens_where_the_check_resolved() {
    let (result, opened) = ensure_moving("x/g.json", 0, false);
    assert!(matches!(result, Ok(CachedOrRedirect::Cached)), "{result:?}");
    assert_eq!(opened.len(), 1);
    assert!(opened[0].ends_with("d/x/f.json"), "{opened:?}");
  }

  #[test]
  fn ensure_cached_moved_into_a_denied_folder_is_refused() {
    let (result, opened) = ensure_moving("secret/f.json", 1, false);
    let err = result.unwrap_err();
    assert!(
      matches!(err.as_kind(), FetchNoFollowErrorKind::PermissionCheck(_)),
      "{err:?}"
    );
    assert_eq!(opened.len(), 1);
  }

  #[test]
  fn ensure_cached_moved_out_of_the_project_is_refused_unopened() {
    let (result, opened) = ensure_moving("outside/f.json", 1, true);
    let err = result.unwrap_err();
    assert!(err.to_string().contains("outside the project"), "{err}");
    // Checked before it is opened there.
    assert_eq!(opened.len(), 1);
  }

  #[test]
  fn ensure_cached_moved_twice_is_refused() {
    let (result, opened) = ensure_moving("x/g.json", 2, false);
    assert!(
      format!("{result:?}").contains("changed while it was being opened"),
      "{result:?}"
    );
    assert_eq!(opened.len(), 2);
  }

  #[test]
  fn source_map_read_moved_twice_is_refused() {
    let (file, opened) = read_moving_for_source_map("x/g.json", 2, false);
    assert!(file.is_none());
    assert_eq!(opened.len(), 2);
  }
}
