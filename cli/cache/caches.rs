// Copyright 2018-2026 the Deno authors. MIT license.

use std::path::PathBuf;
use std::sync::Arc;

use ende_lib::version::ENDE_VERSION_INFO;
use once_cell::sync::OnceCell;

use super::cache_db::CacheDB;
use super::cache_db::CacheDBConfiguration;
use super::check::TYPE_CHECK_CACHE_DB;
use super::check::TYPE_CHECK_CACHE_VERSION;
use super::code_cache::CODE_CACHE_DB;
use super::fast_check::FAST_CHECK_CACHE_DB;
use super::incremental::INCREMENTAL_CACHE_DB;
use super::module_info::MODULE_INFO_CACHE_DB;
use crate::cache::EndeDirProvider;

pub struct Caches {
  dir_provider: Arc<EndeDirProvider>,
  fmt_incremental_cache_db: OnceCell<CacheDB>,
  lint_incremental_cache_db: OnceCell<CacheDB>,
  dep_analysis_db: OnceCell<CacheDB>,
  fast_check_db: OnceCell<CacheDB>,
  type_checking_cache_db: OnceCell<CacheDB>,
  code_cache_db: OnceCell<CacheDB>,
}

impl Caches {
  pub fn new(dir: Arc<EndeDirProvider>) -> Self {
    Self {
      dir_provider: dir,
      fmt_incremental_cache_db: Default::default(),
      lint_incremental_cache_db: Default::default(),
      dep_analysis_db: Default::default(),
      fast_check_db: Default::default(),
      type_checking_cache_db: Default::default(),
      code_cache_db: Default::default(),
    }
  }

  fn make_db(
    cell: &OnceCell<CacheDB>,
    config: &'static CacheDBConfiguration,
    path: Option<PathBuf>,
  ) -> CacheDB {
    Self::make_db_with_version(cell, config, path, ENDE_VERSION_INFO.ende)
  }

  fn make_db_with_version(
    cell: &OnceCell<CacheDB>,
    config: &'static CacheDBConfiguration,
    path: Option<PathBuf>,
    version: &'static str,
  ) -> CacheDB {
    cell
      .get_or_init(|| {
        if let Some(path) = path {
          CacheDB::from_path(config, path, version)
        } else {
          CacheDB::in_memory(config, version)
        }
      })
      .clone()
  }

  pub fn fmt_incremental_cache_db(&self) -> CacheDB {
    Self::make_db(
      &self.fmt_incremental_cache_db,
      &INCREMENTAL_CACHE_DB,
      self
        .dir_provider
        .get_or_create()
        .ok()
        .map(|dir| dir.fmt_incremental_cache_db_file_path()),
    )
  }

  pub fn lint_incremental_cache_db(&self) -> CacheDB {
    Self::make_db(
      &self.lint_incremental_cache_db,
      &INCREMENTAL_CACHE_DB,
      self
        .dir_provider
        .get_or_create()
        .ok()
        .map(|dir| dir.lint_incremental_cache_db_file_path()),
    )
  }

  pub fn dep_analysis_db(&self) -> CacheDB {
    Self::make_db(
      &self.dep_analysis_db,
      &MODULE_INFO_CACHE_DB,
      self
        .dir_provider
        .get_or_create()
        .ok()
        .map(|dir| dir.dep_analysis_db_file_path()),
    )
  }

  pub fn fast_check_db(&self) -> CacheDB {
    Self::make_db(
      &self.fast_check_db,
      &FAST_CHECK_CACHE_DB,
      self
        .dir_provider
        .get_or_create()
        .ok()
        .map(|dir| dir.fast_check_cache_db_file_path()),
    )
  }

  pub fn type_checking_cache_db(&self) -> CacheDB {
    // (Ende only.) Versioned by the type checker's sources too.
    Self::make_db_with_version(
      &self.type_checking_cache_db,
      &TYPE_CHECK_CACHE_DB,
      self
        .dir_provider
        .get_or_create()
        .ok()
        .map(|dir| dir.type_checking_cache_db_file_path()),
      TYPE_CHECK_CACHE_VERSION.as_str(),
    )
  }

  pub fn code_cache_db(&self) -> CacheDB {
    Self::make_db(
      &self.code_cache_db,
      &CODE_CACHE_DB,
      self
        .dir_provider
        .get_or_create()
        .ok()
        .map(|dir| dir.code_cache_db_file_path()),
    )
  }
}
