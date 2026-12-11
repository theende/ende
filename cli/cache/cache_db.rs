// Copyright 2018-2026 the Deno authors. MIT license.

use std::io::IsTerminal;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ende_core::error::AnyError;
use ende_core::parking_lot::Mutex;
use ende_core::parking_lot::MutexGuard;
use ende_core::unsync::spawn_blocking;
use ende_lib::util::hash::FastInsecureHasher;
use ende_runtime::ende_webstorage::rusqlite;
use ende_runtime::ende_webstorage::rusqlite::Connection;
use ende_runtime::ende_webstorage::rusqlite::OptionalExtension;
use ende_runtime::ende_webstorage::rusqlite::Params;
use once_cell::sync::OnceCell;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct CacheDBHash(u64);

impl CacheDBHash {
  pub fn new(hash: u64) -> Self {
    Self(hash)
  }

  pub fn from_hashable(hashable: impl std::hash::Hash) -> Self {
    Self::new(
      // always write in the ende version just in case
      // the clearing on ende version change doesn't work
      FastInsecureHasher::new_ende_versioned()
        .write_hashable(hashable)
        .finish(),
    )
  }
}

impl rusqlite::types::ToSql for CacheDBHash {
  fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
    Ok(rusqlite::types::ToSqlOutput::Owned(
      // sqlite doesn't support u64, but it does support i64 so store
      // this value "incorrectly" as i64 then convert back to u64 on read
      rusqlite::types::Value::Integer(self.0 as i64),
    ))
  }
}

impl rusqlite::types::FromSql for CacheDBHash {
  fn column_result(
    value: rusqlite::types::ValueRef,
  ) -> rusqlite::types::FromSqlResult<Self> {
    match value {
      rusqlite::types::ValueRef::Integer(i) => Ok(Self::new(i as u64)),
      _ => Err(rusqlite::types::FromSqlError::InvalidType),
    }
  }
}

/// What should the cache should do on failure?
#[derive(Debug, Default)]
pub enum CacheFailure {
  /// Return errors if failure mode otherwise unspecified.
  #[default]
  Error,
  /// Create an in-memory cache that is not persistent.
  InMemory,
  /// Create a blackhole cache that ignores writes and returns empty reads.
  Blackhole,
}

/// Configuration SQL and other parameters for a [`CacheDB`].
#[derive(Debug)]
pub struct CacheDBConfiguration {
  /// SQL to run for a new database.
  pub table_initializer: &'static str,
  /// SQL to run when the Ende version changes.
  pub on_version_change: &'static str,
  /// Prepared statements to pre-heat while initializing the database.
  pub preheat_queries: &'static [&'static str],
  /// What the cache should do on failure.
  pub on_failure: CacheFailure,
}

impl CacheDBConfiguration {
  fn create_combined_sql(&self) -> String {
    // WSL-1's filesystem translation layer doesn't support WAL's
    // shared-memory locking, which surfaces as `SQLITE_PROTOCOL` (error
    // code 15: "Database lock protocol error") when two Ende processes
    // open the same cache DB at once. Fall back to TRUNCATE journal mode
    // there. See https://github.com/denoland/deno/issues/26441.
    let journal_mode = if is_wsl1() { "TRUNCATE" } else { "WAL" };
    format!(
      "PRAGMA journal_mode={journal_mode};\
       PRAGMA synchronous=NORMAL;\
       PRAGMA temp_store=memory;\
       PRAGMA page_size=4096;\
       PRAGMA mmap_size=6000000;\
       PRAGMA optimize;\
       CREATE TABLE IF NOT EXISTS info (key TEXT PRIMARY KEY, value TEXT NOT NULL);\
       {table_initializer}",
      table_initializer = self.table_initializer
    )
  }
}

/// Returns whether the underlying `osrelease` string was produced by
/// the WSL-1 kernel. The WSL-1 kernel string contains "Microsoft"; the
/// WSL-2 kernel string contains both "microsoft" and "WSL2".
#[cfg(any(target_os = "linux", test))]
fn parse_wsl1_from_osrelease(osrelease: &str) -> bool {
  let lower = osrelease.to_ascii_lowercase();
  lower.contains("microsoft") && !lower.contains("wsl2")
}

#[cfg(target_os = "linux")]
fn is_wsl1() -> bool {
  use std::sync::OnceLock;
  static IS_WSL1: OnceLock<bool> = OnceLock::new();
  *IS_WSL1.get_or_init(|| {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
      .map(|s| parse_wsl1_from_osrelease(&s))
      .unwrap_or(false)
  })
}

#[cfg(not(target_os = "linux"))]
fn is_wsl1() -> bool {
  false
}

#[derive(Debug)]
enum ConnectionState {
  Connected(Connection),
  Blackhole,
  Error(Arc<AnyError>),
}

/// The bundled SQLite's first-time initialization (`sqlite3_initialize` ->
/// `sqlite3MutexInit`) is unsafe to enter from two threads at once: on
/// weak-memory architectures (arm64) a thread that observes `xMutexAlloc`
/// already set skips the vtable copy but may read a stale NULL `xMutexInit`
/// and call through it. Run the first initialization serially here before
/// the eager-init threads open their connections in parallel.
/// See https://github.com/denoland/deno/issues/37045.
fn ensure_sqlite_initialized() {
  static SQLITE_INIT: std::sync::Once = std::sync::Once::new();
  SQLITE_INIT.call_once(|| {
    // Opening any connection drives `sqlite3_initialize()` to completion.
    drop(Connection::open_in_memory());
  });
}

/// A cache database that eagerly initializes itself off-thread, preventing initialization operations
/// from blocking the main thread.
#[derive(Debug, Clone)]
pub struct CacheDB {
  // TODO(mmastrac): We can probably simplify our thread-safe implementation here
  conn: Arc<Mutex<OnceCell<ConnectionState>>>,
  path: Option<PathBuf>,
  config: &'static CacheDBConfiguration,
  version: &'static str,
}

impl Drop for CacheDB {
  fn drop(&mut self) {
    // No need to clean up an in-memory cache in an way -- just drop and go.
    let path = match self.path.take() {
      Some(path) => path,
      _ => return,
    };

    // If Ende is panicking, tokio is sometimes gone before we have a chance to shutdown. In
    // that case, we just allow the drop to happen as expected.
    if tokio::runtime::Handle::try_current().is_err() {
      return;
    }

    // For on-disk caches, see if we're the last holder of the Arc.
    let arc = std::mem::take(&mut self.conn);
    if let Ok(inner) = Arc::try_unwrap(arc) {
      // Hand off SQLite connection to another thread to do the surprisingly expensive cleanup
      let inner = inner.into_inner().into_inner();
      if let Some(conn) = inner {
        spawn_blocking(move || {
          drop(conn);
          log::trace!(
            "Cleaned up SQLite connection at {}",
            path.to_string_lossy()
          );
        });
      }
    }
  }
}

impl CacheDB {
  pub fn in_memory(
    config: &'static CacheDBConfiguration,
    version: &'static str,
  ) -> Self {
    CacheDB {
      conn: Arc::new(Mutex::new(OnceCell::new())),
      path: None,
      config,
      version,
    }
  }

  pub fn from_path(
    config: &'static CacheDBConfiguration,
    path: PathBuf,
    version: &'static str,
  ) -> Self {
    log::debug!("Opening cache {}...", path.to_string_lossy());
    let new = Self {
      conn: Arc::new(Mutex::new(OnceCell::new())),
      path: Some(path),
      config,
      version,
    };

    // Finish the process-wide SQLite init on this thread so the eager
    // init threads below never race it.
    ensure_sqlite_initialized();
    new.spawn_eager_init_thread();
    new
  }

  /// Useful for testing: re-create this cache DB with a different current version.
  #[cfg(test)]
  pub(crate) fn recreate_with_version(mut self, version: &'static str) -> Self {
    // By taking the lock, we know there are no initialization threads alive
    drop(self.conn.lock());

    let arc = std::mem::take(&mut self.conn);
    let conn = match Arc::try_unwrap(arc) {
      Err(_) => panic!("Failed to unwrap connection"),
      Ok(conn) => match conn.into_inner().into_inner() {
        Some(ConnectionState::Connected(conn)) => conn,
        _ => panic!("Connection had failed and cannot be unwrapped"),
      },
    };

    Self::initialize_connection(self.config, &conn, version).unwrap();

    let cell = OnceCell::new();
    _ = cell.set(ConnectionState::Connected(conn));
    Self {
      conn: Arc::new(Mutex::new(cell)),
      path: self.path.clone(),
      config: self.config,
      version,
    }
  }

  fn spawn_eager_init_thread(&self) {
    let clone = self.clone();
    debug_assert!(tokio::runtime::Handle::try_current().is_ok());
    spawn_blocking(move || {
      let lock = clone.conn.lock();
      clone.initialize(&lock);
    });
  }

  /// Open the connection in memory or on disk.
  fn actually_open_connection(
    &self,
    path: Option<&Path>,
  ) -> Result<Connection, rusqlite::Error> {
    // In-memory caches skip from_path(), so guard the open itself too.
    ensure_sqlite_initialized();
    match path {
      // This should never fail unless something is very wrong
      None => Connection::open_in_memory(),
      Some(path) => Connection::open(path),
    }
  }

  /// Attempt to initialize that connection.
  fn initialize_connection(
    config: &CacheDBConfiguration,
    conn: &Connection,
    version: &str,
  ) -> Result<(), rusqlite::Error> {
    let sql = config.create_combined_sql();
    conn.execute_batch(&sql)?;

    // Check the version
    let read_version = || {
      conn
        .query_row(
          "SELECT value FROM info WHERE key='CLI_VERSION' LIMIT 1",
          [],
          |row| row.get::<_, String>(0),
        )
        .optional()
        .map(Option::unwrap_or_default)
    };

    // If Ende has been upgraded, run the SQL to update the version.
    // (Ende only.) Check again inside a write transaction, so that when
    // several processes open a new cache at once only the first clears it;
    // otherwise a later one would delete what the others already wrote.
    if read_version()? != version {
      let tx = rusqlite::Transaction::new_unchecked(
        conn,
        rusqlite::TransactionBehavior::Immediate,
      )?;
      if read_version()? != version {
        tx.execute_batch(config.on_version_change)?;
        let mut stmt = tx.prepare(
          "INSERT OR REPLACE INTO info (key, value) VALUES (?1, ?2)",
        )?;
        stmt.execute(["CLI_VERSION", version])?;
      }
      tx.commit()?;
    }

    // Preheat any prepared queries
    for preheat in config.preheat_queries {
      drop(conn.prepare_cached(preheat)?);
    }
    Ok(())
  }

  /// Open and initialize a connection.
  fn open_connection_and_init(
    &self,
    path: Option<&Path>,
  ) -> Result<Connection, rusqlite::Error> {
    let conn = self.actually_open_connection(path)?;
    Self::initialize_connection(self.config, &conn, self.version)?;
    Ok(conn)
  }

  /// This function represents the policy for dealing with corrupted cache files. We try fairly aggressively
  /// to repair the situation, and if we can't, we prefer to log noisily and continue with in-memory caches.
  fn open_connection(&self) -> Result<ConnectionState, AnyError> {
    open_connection(self.config, self.path.as_deref(), |maybe_path| {
      self.open_connection_and_init(maybe_path)
    })
  }

  fn initialize<'a>(
    &self,
    lock: &'a MutexGuard<OnceCell<ConnectionState>>,
  ) -> &'a ConnectionState {
    lock.get_or_init(|| match self.open_connection() {
      Ok(conn) => conn,
      Err(e) => ConnectionState::Error(e.into()),
    })
  }

  pub fn with_connection<T: Default>(
    &self,
    f: impl FnOnce(&Connection) -> Result<T, AnyError>,
  ) -> Result<T, AnyError> {
    let lock = self.conn.lock();
    let conn = self.initialize(&lock);

    match conn {
      ConnectionState::Blackhole => {
        // Cache is a blackhole - nothing in or out.
        Ok(T::default())
      }
      ConnectionState::Error(e) => {
        // This isn't ideal because we lose the original underlying error
        let err = AnyError::msg(e.clone().to_string());
        Err(err)
      }
      ConnectionState::Connected(conn) => f(conn),
    }
  }

  #[cfg(test)]
  pub fn ensure_connected(&self) -> Result<(), AnyError> {
    self.with_connection(|_| Ok(()))
  }

  pub fn execute(
    &self,
    sql: &'static str,
    params: impl Params,
  ) -> Result<usize, AnyError> {
    self.with_connection(|conn| {
      let mut stmt = conn.prepare_cached(sql)?;
      let res = stmt.execute(params)?;
      Ok(res)
    })
  }

  pub fn exists(
    &self,
    sql: &'static str,
    params: impl Params,
  ) -> Result<bool, AnyError> {
    self.with_connection(|conn| {
      let mut stmt = conn.prepare_cached(sql)?;
      let res = stmt.exists(params)?;
      Ok(res)
    })
  }

  /// Query a row from the database with a mapping function.
  pub fn query_row<T, F>(
    &self,
    sql: &'static str,
    params: impl Params,
    f: F,
  ) -> Result<Option<T>, AnyError>
  where
    F: FnOnce(&rusqlite::Row<'_>) -> Result<T, AnyError>,
  {
    let res = self.with_connection(|conn| {
      let mut stmt = conn.prepare_cached(sql)?;
      let mut rows = stmt.query(params)?;
      if let Some(row) = rows.next()? {
        let res = f(row)?;
        Ok(Some(res))
      } else {
        Ok(None)
      }
    })?;
    Ok(res)
  }
}

/// This function represents the policy for dealing with corrupted cache files. We try fairly aggressively
/// to repair the situation, and if we can't, we prefer to log noisily and continue with in-memory caches.
fn open_connection(
  config: &CacheDBConfiguration,
  path: Option<&Path>,
  open_connection_and_init: impl Fn(
    Option<&Path>,
  ) -> Result<Connection, rusqlite::Error>,
) -> Result<ConnectionState, AnyError> {
  // (Ende only.) Create the parent folder before the first open, not after
  // it fails. When SQLite can't create the file, it opens it read-only
  // instead; if another process creates the folder and file in between, the
  // connection ends up read-only and every write to it fails.
  if let Some(parent) = path.and_then(Path::parent)
    && !parent.is_dir()
  {
    match std::fs::create_dir_all(parent) {
      Ok(()) => log::debug!("Created parent directory for cache db."),
      Err(err) => {
        log::debug!("Failed creating the cache db parent dir: {:#}", err);
      }
    }
  }

  let Some(path) = path else {
    return match open_connection_and_init(None) {
      Ok(conn) => Ok(ConnectionState::Connected(conn)),
      Err(err) => {
        // If an in-memory DB fails, that's game over
        log::error!("Failed to initialize in-memory cache database.");
        Err(err.into())
      }
    };
  };

  // (Ende only.) Open under a shared lock on the recovery lock, which a
  // recovery takes exclusively, so the file can't be replaced between
  // SQLite opening it and first reading it. SQLite finds the WAL and
  // shared-memory files by name: a connection opened on the old file could
  // read the new database's pages from the new WAL, succeed, and fail later
  // ("file is not a database") once the WAL was written back into the new
  // main file. The lock is released before any recovery, which takes it
  // exclusively.
  let err = {
    let _shared_lock = lock_recovery_lock(path, LockMode::Shared);
    // Success on first try? We hope that this is the case.
    match open_connection_and_init(Some(path)) {
      Ok(conn) => return Ok(ConnectionState::Connected(conn)),
      Err(err) if is_read_only_error(&err) => err,
      // (Ende only.) Retry every failure before giving up, and delete the
      // file only when SQLite says it is corrupt. Errors such as SQLITE_BUSY
      // come from other processes opening the same database at the same
      // moment. Upstream Deno deleted the file when its second attempt met
      // them: in a fresh cache folder the first open failed with
      // SQLITE_CANTOPEN, and the retry then got SQLITE_BUSY. Deleting the
      // file under other processes breaks their connections: the new main
      // file shares the old one's WAL and shared-memory files, and
      // connections on either file can lose tables ("no such table:
      // codecache").
      Err(err) => match retry_open(path, err, &open_connection_and_init) {
        Ok(conn) => return Ok(ConnectionState::Connected(conn)),
        Err(err) => err,
      },
    }
  };

  // reduce logging for readonly file system
  if is_read_only_error(&err) {
    log::debug!(
      "Failed creating cache db. Folder readonly: {}",
      path.display()
    );
    // (Ende only.) SQLite also reports a read-only database while another
    // process is replacing a corrupt one: wait for that and open it again. In
    // a folder that really is read-only, the recovery lock can't be created,
    // so this falls through at once.
    if let Some(conn) = recover_database(
      path,
      std::io::stderr().is_terminal(),
      &open_connection_and_init,
    ) {
      return Ok(ConnectionState::Connected(conn));
    }
    return handle_failure_mode(config, err, open_connection_and_init);
  }

  let is_tty = std::io::stderr().is_terminal();
  if let Some(conn) = recover_database(path, is_tty, &open_connection_and_init)
  {
    return Ok(ConnectionState::Connected(conn));
  }

  log_failure_mode(path, is_tty, config);
  handle_failure_mode(config, err, open_connection_and_init)
}

fn is_read_only_error(err: &rusqlite::Error) -> bool {
  matches!(
    err,
    rusqlite::Error::SqliteFailure(ffi_err, _)
      if ffi_err.code == rusqlite::ErrorCode::ReadOnly
  )
}

/// Returns whether the error is transient lock contention that just means
/// another process is currently operating on the database (e.g. recovering a
/// WAL-mode database file, which surfaces as `SQLITE_BUSY_RECOVERY`). The
/// underlying file is not corrupt and the operation should be retried rather
/// than the file deleted.
///
/// (Ende only.) Also counts `SQLITE_PROTOCOL`, which SQLite documents as a
/// race between processes setting up their WAL connections.
fn is_lock_contention_error(err: &rusqlite::Error) -> bool {
  matches!(
    err,
    rusqlite::Error::SqliteFailure(ffi_err, _)
      if matches!(
        ffi_err.code,
        rusqlite::ErrorCode::DatabaseBusy
          | rusqlite::ErrorCode::DatabaseLocked
          | rusqlite::ErrorCode::FileLockingProtocolFailed
      )
  )
}

/// (Ende only.) Returns whether SQLite reports the database file itself as
/// damaged (`SQLITE_CORRUPT`, `SQLITE_NOTADB`). Only these justify deleting
/// a cache database; another process can't cause them by using the file.
fn is_corruption_error(err: &rusqlite::Error) -> bool {
  matches!(
    err,
    rusqlite::Error::SqliteFailure(ffi_err, _)
      if matches!(
        ffi_err.code,
        rusqlite::ErrorCode::DatabaseCorrupt
          | rusqlite::ErrorCode::NotADatabase
      )
  )
}

/// (Ende only.) Deletes a database file along with its WAL, shared-memory
/// and rollback journal files, so a new database never pairs with a stale
/// WAL left by the old one.
/// (Ende only.) The last attempt to open the database, which replaces it if
/// SQLite says it is corrupt. Two processes can find the same corrupt file at
/// once; if each deleted it, the slower one would delete the database the
/// faster one had just created and was using, and a process opening the file
/// while it is being replaced gets errors other than corruption. So this runs
/// under an exclusive lock on `<path>.recover.lock` and opens the database
/// again once it has the lock: if another process has replaced it meanwhile,
/// that database is used, and it is deleted only if this open also finds it
/// corrupt. The lock file stays, since deleting it would let two processes
/// hold locks on different files. Returns `None` if the database still can't
/// be opened, or the lock can't be taken (then nothing is deleted).
fn recover_database(
  path: &Path,
  is_tty: bool,
  open_connection_and_init: impl Fn(
    Option<&Path>,
  ) -> Result<Connection, rusqlite::Error>,
) -> Option<Connection> {
  let _lock_file = lock_recovery_lock(path, LockMode::Exclusive)?;

  // Another process may still be setting the new database up, so contention
  // is retried here as on any other open.
  let err = match open_connection_and_init(Some(path)) {
    Ok(conn) => return Some(conn),
    Err(err) => err,
  };
  let err = match retry_open(path, err, &open_connection_and_init) {
    Ok(conn) => return Some(conn),
    Err(err) => err,
  };
  if !is_corruption_error(&err) {
    return None;
  }
  log::log!(
    if is_tty {
      log::Level::Warn
    } else {
      log::Level::Trace
    },
    "Cache database '{}' is corrupt, deleting and retrying... ({err:?})",
    path.to_string_lossy()
  );
  remove_database_files_with_retry(path).ok()?;
  open_connection_and_init(Some(path)).ok()
  // `_lock_file` is dropped, and the lock released, after the new database
  // is created and initialized.
}

#[derive(Clone, Copy)]
enum LockMode {
  Shared,
  Exclusive,
}

/// (Ende only.) Locks `<path>.recover.lock`: exclusively to replace a corrupt
/// database, shared to open one. Returns `None`, after logging why, if the
/// lock file can't be created or locked, as in a read-only folder; the
/// caller then goes on without it.
fn lock_recovery_lock(path: &Path, mode: LockMode) -> Option<std::fs::File> {
  let mut lock_path = path.as_os_str().to_owned();
  lock_path.push(".recover.lock");
  let lock_file = std::fs::OpenOptions::new()
    .create(true)
    .truncate(false)
    .write(true)
    .open(&lock_path)
    .inspect_err(|err| {
      log::debug!("Could not open cache recovery lock: {err:#}");
    })
    .ok()?;
  match mode {
    LockMode::Shared => lock_file.lock_shared(),
    LockMode::Exclusive => lock_file.lock(),
  }
  .inspect_err(|err| {
    log::debug!("Could not lock cache recovery lock: {err:#}");
  })
  .ok()?;
  Some(lock_file)
}

/// (Ende only.) On Windows, a file can't be deleted while another process has
/// it open. During a recovery that is a process whose own open of the corrupt
/// file is failing, and it closes the file a moment later, so deleting is
/// retried with the same backoff as lock contention.
fn remove_database_files_with_retry(path: &Path) -> std::io::Result<()> {
  let mut delay = LOCK_CONTENTION_BASE_DELAY;
  let mut attempt = 0;
  loop {
    match remove_database_files(path) {
      Ok(()) => return Ok(()),
      Err(err) if attempt < LOCK_CONTENTION_RETRIES => {
        attempt += 1;
        log::debug!(
          "Could not delete cache database '{}', retrying in {}ms ({err:#}).",
          path.to_string_lossy(),
          delay.as_millis(),
        );
        std::thread::sleep(delay);
        delay = (delay * 2).min(LOCK_CONTENTION_MAX_DELAY);
      }
      Err(err) => return Err(err),
    }
  }
}

fn remove_database_files(path: &Path) -> std::io::Result<()> {
  for suffix in ["", "-wal", "-shm", "-journal"] {
    let mut companion = path.as_os_str().to_owned();
    companion.push(suffix);
    match std::fs::remove_file(&companion) {
      Ok(()) => {}
      Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
      Err(err) => return Err(err),
    }
  }
  Ok(())
}

/// Maximum number of times to retry opening a database that is busy because
/// another process is operating on it.
const LOCK_CONTENTION_RETRIES: u32 = 7;
/// Base delay used for the first retry; doubles on each subsequent retry up to
/// [`LOCK_CONTENTION_MAX_DELAY`]. The default schedule waits ~1.3s in total.
const LOCK_CONTENTION_BASE_DELAY: Duration = Duration::from_millis(10);
const LOCK_CONTENTION_MAX_DELAY: Duration = Duration::from_millis(1000);

/// Retry opening the database after `err`. Lock contention (for example
/// another process recovering a WAL-mode database, SQLITE_BUSY_RECOVERY) is
/// retried with exponential backoff, up to [`LOCK_CONTENTION_RETRIES`] times;
/// see https://github.com/denoland/deno/issues/27283. Any other error gets
/// one immediate retry, and a second such error ends the retries. Returns
/// the last error if the database still can't be opened.
///
/// (Ende only.) Upstream Deno checks for contention only after the first
/// attempt, so contention met on the second attempt led to deleting the file.
fn retry_open(
  path: &Path,
  mut err: rusqlite::Error,
  open_connection_and_init: impl Fn(
    Option<&Path>,
  ) -> Result<Connection, rusqlite::Error>,
) -> Result<Connection, rusqlite::Error> {
  let mut delay = LOCK_CONTENTION_BASE_DELAY;
  let mut attempt = 0;
  let mut retried_other_error = false;
  loop {
    if is_lock_contention_error(&err) {
      if attempt == LOCK_CONTENTION_RETRIES {
        break;
      }
      attempt += 1;
      log::debug!(
        "Cache database '{}' is locked by another process, retrying in {}ms (attempt {}/{}).",
        path.to_string_lossy(),
        delay.as_millis(),
        attempt,
        LOCK_CONTENTION_RETRIES,
      );
      std::thread::sleep(delay);
      delay = (delay * 2).min(LOCK_CONTENTION_MAX_DELAY);
    } else if retried_other_error {
      break;
    } else {
      retried_other_error = true;
      // There are rare times in the tests when we can't initialize a cache DB the first time, but it succeeds the second time, so
      // we don't log these at a debug level.
      log::trace!(
        "Could not initialize cache database '{}', retrying... ({err:?})",
        path.to_string_lossy(),
      );
    }
    match open_connection_and_init(Some(path)) {
      Ok(conn) => return Ok(conn),
      Err(next_err) => err = next_err,
    }
  }
  Err(err)
}

fn log_failure_mode(path: &Path, is_tty: bool, config: &CacheDBConfiguration) {
  match config.on_failure {
    CacheFailure::InMemory => {
      log::log!(
        if is_tty {
          log::Level::Error
        } else {
          log::Level::Trace
        },
        "Failed to open cache file '{}', opening in-memory cache.",
        path.display()
      );
    }
    CacheFailure::Blackhole => {
      log::log!(
        if is_tty {
          log::Level::Error
        } else {
          log::Level::Trace
        },
        "Failed to open cache file '{}', performance may be degraded.",
        path.display()
      );
    }
    CacheFailure::Error => {
      log::error!(
        "Failed to open cache file '{}', expect further errors.",
        path.display()
      );
    }
  }
}

fn handle_failure_mode(
  config: &CacheDBConfiguration,
  err: rusqlite::Error,
  open_connection_and_init: impl Fn(
    Option<&Path>,
  ) -> Result<Connection, rusqlite::Error>,
) -> Result<ConnectionState, AnyError> {
  match config.on_failure {
    CacheFailure::InMemory => {
      Ok(ConnectionState::Connected(open_connection_and_init(None)?))
    }
    CacheFailure::Blackhole => Ok(ConnectionState::Blackhole),
    CacheFailure::Error => Err(err.into()),
  }
}

#[cfg(test)]
mod tests {
  use test_util::TempDir;

  use super::*;

  static TEST_DB: CacheDBConfiguration = CacheDBConfiguration {
    table_initializer: "create table if not exists test(value TEXT);",
    on_version_change: "delete from test;",
    preheat_queries: &[],
    on_failure: CacheFailure::InMemory,
  };

  static TEST_DB_BLACKHOLE: CacheDBConfiguration = CacheDBConfiguration {
    table_initializer: "syntax error", // intentionally cause an error
    on_version_change: "",
    preheat_queries: &[],
    on_failure: CacheFailure::Blackhole,
  };

  static TEST_DB_ERROR: CacheDBConfiguration = CacheDBConfiguration {
    table_initializer: "syntax error", // intentionally cause an error
    on_version_change: "",
    preheat_queries: &[],
    on_failure: CacheFailure::Error,
  };

  static BAD_SQL_TEST_DB: CacheDBConfiguration = CacheDBConfiguration {
    table_initializer: "bad sql;",
    on_version_change: "delete from test;",
    preheat_queries: &[],
    on_failure: CacheFailure::InMemory,
  };

  #[tokio::test]
  async fn simple_database() {
    let db = CacheDB::in_memory(&TEST_DB, "1.0");
    db.ensure_connected()
      .expect("Failed to initialize in-memory database");

    db.execute("insert into test values (?1)", [1]).unwrap();
    let res = db
      .query_row("select * from test", [], |row| {
        Ok(row.get::<_, String>(0).unwrap())
      })
      .unwrap();
    assert_eq!(res, Some("1".into()));
  }

  #[tokio::test]
  async fn bad_sql() {
    let db = CacheDB::in_memory(&BAD_SQL_TEST_DB, "1.0");
    db.ensure_connected()
      .expect_err("Expected to fail, but succeeded");
  }

  #[tokio::test]
  async fn failure_mode_in_memory() {
    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    let state = open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
      match maybe_path {
        // this error was chosen because it was an error easy to construct
        Some(_) => Err(rusqlite::Error::SqliteSingleThreadedMode),
        None => Ok(Connection::open_in_memory().unwrap()),
      }
    })
    .unwrap();
    assert!(matches!(state, ConnectionState::Connected(_)));
  }

  #[tokio::test]
  async fn lock_contention_retries_then_succeeds() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    let attempts = AtomicUsize::new(0);
    let state = open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
      let n = attempts.fetch_add(1, Ordering::SeqCst);
      if n < 2 {
        // SQLITE_BUSY_RECOVERY (261): another process is recovering the WAL db.
        Err(rusqlite::Error::SqliteFailure(
          rusqlite::ffi::Error::new(261),
          Some("recovering".to_string()),
        ))
      } else {
        Connection::open(maybe_path.unwrap())
      }
    })
    .unwrap();
    assert!(matches!(state, ConnectionState::Connected(_)));
    // The first open plus at least two retries should have happened.
    assert!(attempts.load(Ordering::SeqCst) >= 3);
    // The file must not have been deleted — it was never corrupt.
    assert!(path.exists());
  }

  #[tokio::test]
  async fn lock_contention_does_not_delete_on_giving_up() {
    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    // Create a sentinel file so we can assert it is not deleted.
    std::fs::write(&path, b"not a real db").unwrap();
    let state = open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
      match maybe_path {
        // Always busy: simulate a database that never finishes recovering.
        Some(_) => Err(rusqlite::Error::SqliteFailure(
          rusqlite::ffi::Error::new(261),
          Some("recovering".to_string()),
        )),
        None => Ok(Connection::open_in_memory().unwrap()),
      }
    })
    .unwrap();
    // Falls back to the in-memory failure mode rather than erroring.
    assert!(matches!(state, ConnectionState::Connected(_)));
    // Crucially, the on-disk file owned by another process is preserved.
    assert!(path.exists());
  }

  fn sqlite_error(code: std::ffi::c_int) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None)
  }

  /// Opens `path` the way `CacheDB` does, with `TEST_DB`.
  fn open_and_init_test_db(path: &Path) -> Result<Connection, rusqlite::Error> {
    let conn = Connection::open(path)?;
    CacheDB::initialize_connection(&TEST_DB, &conn, "1.0")?;
    Ok(conn)
  }

  fn companion_path(path: &Path, suffix: &str) -> PathBuf {
    let mut companion = path.as_os_str().to_owned();
    companion.push(suffix);
    PathBuf::from(companion)
  }

  // (Ende only.) Regression test: a fresh cache folder makes the first open
  // fail with SQLITE_CANTOPEN, and the retry then meets another process's
  // lock (SQLITE_BUSY). That used to delete the database under the process
  // holding it.
  #[tokio::test]
  async fn contention_on_retry_does_not_delete() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    let other = open_and_init_test_db(&path).unwrap();
    other
      .execute("insert into test values ('kept')", [])
      .unwrap();

    let attempts = AtomicUsize::new(0);
    let state = open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
      match attempts.fetch_add(1, Ordering::SeqCst) {
        0 => Err(sqlite_error(rusqlite::ffi::SQLITE_CANTOPEN)),
        1 | 2 => Err(sqlite_error(rusqlite::ffi::SQLITE_BUSY)),
        _ => match maybe_path {
          Some(path) => open_and_init_test_db(path),
          None => Connection::open_in_memory(),
        },
      }
    })
    .unwrap();

    let ConnectionState::Connected(conn) = state else {
      panic!("expected a connection");
    };
    // The on-disk database, not the in-memory fallback.
    let value: String = conn
      .query_row("select value from test", [], |row| row.get(0))
      .unwrap();
    assert_eq!(value, "kept");
    // The other connection still sees its table and the new writes.
    conn.execute("insert into test values ('new')", []).unwrap();
    let count: i64 = other
      .query_row("select count(*) from test", [], |row| row.get(0))
      .unwrap();
    assert_eq!(count, 2);
  }

  // (Ende only.)
  #[tokio::test]
  async fn non_corruption_failure_never_deletes() {
    for code in [
      rusqlite::ffi::SQLITE_CANTOPEN,
      rusqlite::ffi::SQLITE_IOERR,
      rusqlite::ffi::SQLITE_ERROR,
      rusqlite::ffi::SQLITE_BUSY,
      rusqlite::ffi::SQLITE_LOCKED,
      rusqlite::ffi::SQLITE_PROTOCOL,
      rusqlite::ffi::SQLITE_READONLY,
    ] {
      let temp_dir = TempDir::new();
      let path = temp_dir.path().join("data").to_path_buf();
      let files = [
        path.clone(),
        companion_path(&path, "-wal"),
        companion_path(&path, "-shm"),
        companion_path(&path, "-journal"),
      ];
      for file in &files {
        std::fs::write(file, b"in use by another process").unwrap();
      }
      let state =
        open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
          match maybe_path {
            Some(_) => Err(sqlite_error(code)),
            None => Connection::open_in_memory(),
          }
        })
        .unwrap();
      // Falls back to the configured in-memory cache.
      assert!(matches!(state, ConnectionState::Connected(_)));
      for file in &files {
        assert!(file.exists(), "code {code} deleted {}", file.display());
      }
    }
  }

  // (Ende only.)
  #[tokio::test]
  async fn corruption_deletes_database_wal_shm_and_journal() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    for code in [rusqlite::ffi::SQLITE_CORRUPT, rusqlite::ffi::SQLITE_NOTADB] {
      let temp_dir = TempDir::new();
      let path = temp_dir.path().join("data").to_path_buf();
      let files = [
        path.clone(),
        companion_path(&path, "-wal"),
        companion_path(&path, "-shm"),
        companion_path(&path, "-journal"),
      ];
      for file in &files {
        std::fs::write(file, b"corrupt").unwrap();
      }
      let attempts = AtomicUsize::new(0);
      let state =
        open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
          // The first open, its retry, and the recheck under the recovery
          // lock and its retry all find the file corrupt.
          if attempts.fetch_add(1, Ordering::SeqCst) < 4 {
            return Err(sqlite_error(code));
          }
          // The open after deleting sees none of the old files.
          for file in &files {
            assert!(!file.exists(), "{} was kept", file.display());
          }
          open_and_init_test_db(maybe_path.unwrap())
        })
        .unwrap();
      assert!(matches!(state, ConnectionState::Connected(_)));
      assert_eq!(attempts.load(Ordering::SeqCst), 5);
    }
  }

  // (Ende only.) Process A has already replaced a corrupt database when
  // process B, which saw the corrupt file a moment earlier, starts its own
  // recovery. B must use A's database, not delete it.
  #[tokio::test]
  async fn recovery_keeps_a_database_another_process_recovered() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    let a = open_and_init_test_db(&path).unwrap();
    a.execute("insert into test values ('from a')", []).unwrap();

    let attempts = AtomicUsize::new(0);
    let state = open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
      // B's first open and its retry both still saw the corrupt file.
      if attempts.fetch_add(1, Ordering::SeqCst) < 2 {
        return Err(sqlite_error(rusqlite::ffi::SQLITE_CORRUPT));
      }
      open_and_init_test_db(maybe_path.unwrap())
    })
    .unwrap();
    let ConnectionState::Connected(b) = state else {
      panic!("expected a connection");
    };
    let count = |conn: &Connection| -> i64 {
      conn
        .query_row(
          "select count(*) from test where value = 'from a'",
          [],
          |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(count(&b), 1, "B must open the database A recovered");
    let fresh = open_and_init_test_db(&path).unwrap();
    assert_eq!(count(&fresh), 1, "A's database must still be on disk");
  }

  // (Ende only.) Threads that open the same corrupt file at once all end up
  // on one database: only one of them replaces it.
  #[test]
  fn concurrent_recoveries_share_one_database() {
    use std::sync::Arc;
    use std::sync::Barrier;

    const THREADS: usize = 8;
    for _ in 0..20 {
      let temp_dir = TempDir::new();
      let path = temp_dir.path().join("data").to_path_buf();
      std::fs::write(&path, vec![0xAB; 4096]).unwrap();
      let barrier = Arc::new(Barrier::new(THREADS));
      let handles = (0..THREADS)
        .map(|_| {
          let path = path.clone();
          let barrier = barrier.clone();
          std::thread::spawn(move || {
            barrier.wait();
            let state =
              open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
                open_and_init_test_db(maybe_path.unwrap())
              })
              .unwrap();
            let ConnectionState::Connected(conn) = state else {
              panic!("expected a connection");
            };
            conn
          })
        })
        .collect::<Vec<_>>();
      let conns = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
      conns[0]
        .execute("insert into test values ('shared')", [])
        .unwrap();
      for conn in &conns {
        let count: i64 = conn
          .query_row("select count(*) from test", [], |r| r.get(0))
          .unwrap();
        assert_eq!(count, 1, "a connection is on a deleted database");
      }
    }
  }

  // (Ende only.) A process that opens the corrupt file just before another
  // replaces it must not end up on the deleted file. SQLite opens the main
  // file at once but reads it only when queried, and finds the WAL and
  // shared-memory files by name. So the first process's queries could read
  // the new database's pages from the new WAL and succeed, and once the WAL
  // was written back into the new main file, it read the deleted one ("file
  // is not a database"). Here thread A has opened the file and not yet
  // queried it when the main thread recovers the database.
  #[test]
  fn open_just_before_a_recovery_does_not_use_the_deleted_file() {
    use std::cell::Cell;
    use std::sync::mpsc;

    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    std::fs::write(&path, vec![0xAB; 4096]).unwrap();
    let (opened_tx, opened_rx) = mpsc::channel::<()>();
    let (recovered_tx, recovered_rx) = mpsc::channel::<()>();
    let a = {
      let path = path.clone();
      std::thread::spawn(move || {
        let first = Cell::new(true);
        let state = open_connection(&TEST_DB, Some(&path), |maybe_path| {
          let conn = Connection::open(maybe_path.unwrap())?;
          if first.replace(false) {
            opened_tx.send(()).unwrap();
            // Without the fix the recovery finishes in this pause; with it,
            // the recovery waits for this open to finish.
            let _ = recovered_rx.recv_timeout(Duration::from_millis(500));
          }
          CacheDB::initialize_connection(&TEST_DB, &conn, "1.0")?;
          Ok(conn)
        })
        .unwrap();
        let ConnectionState::Connected(conn) = state else {
          panic!("expected a connection");
        };
        conn
      })
    };
    opened_rx.recv().unwrap();
    let state = open_connection(&TEST_DB, Some(&path), |maybe_path| {
      open_and_init_test_db(maybe_path.unwrap())
    })
    .unwrap();
    let _ = recovered_tx.send(());
    let ConnectionState::Connected(b) = state else {
      panic!("expected a connection");
    };
    let a = a.join().unwrap();
    b.execute("insert into test values ('shared')", []).unwrap();
    b.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let count: i64 = a
      .query_row("select count(*) from test", [], |r| r.get(0))
      .unwrap();
    assert_eq!(count, 1, "the connection is on a deleted database");
  }

  // (Ende only.) On Windows a file another process still has open can't be
  // deleted, which during a recovery lasts only until that process's failed
  // open closes it. Deleting is retried; here the folder is read-only (so
  // deleting fails) until another thread makes it writable again.
  #[cfg(unix)]
  #[test]
  fn removing_database_files_retries_a_temporary_failure() {
    use std::os::unix::fs::PermissionsExt;

    let temp_dir = TempDir::new();
    let dir = temp_dir.path().join("cache").to_path_buf();
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("data");
    std::fs::write(&path, b"corrupt").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555))
      .unwrap();
    let restore = {
      let dir = dir.clone();
      std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
          .unwrap();
      })
    };
    let result = remove_database_files_with_retry(&path);
    restore.join().unwrap();
    result.unwrap();
    assert!(!path.exists());
  }

  // (Ende only.)
  #[tokio::test]
  async fn not_a_database_file_is_replaced() {
    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data").to_path_buf();
    std::fs::write(&path, vec![0xAB; 4096]).unwrap();
    let state = open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
      match maybe_path {
        Some(path) => open_and_init_test_db(path),
        None => panic!("should not fall back to memory"),
      }
    })
    .unwrap();
    let ConnectionState::Connected(conn) = state else {
      panic!("expected a connection");
    };
    conn.execute("insert into test values ('x')", []).unwrap();
  }

  // (Ende only.) Threads with their own connections open one new database
  // at once, as several processes do with a fresh cache folder. Every one
  // must end up on the shared file and see the others' writes.
  #[tokio::test]
  async fn concurrent_first_opens_share_one_database() {
    const THREADS: usize = 16;
    for _ in 0..5 {
      let temp_dir = TempDir::new();
      // The folder doesn't exist yet, like a fresh cache folder.
      let path = temp_dir.path().join("missing").join("data").to_path_buf();
      let barrier = Arc::new(std::sync::Barrier::new(THREADS));
      let handles = (0..THREADS)
        .map(|i| {
          let path = path.clone();
          let barrier = barrier.clone();
          std::thread::spawn(move || {
            barrier.wait();
            let state =
              open_connection(&TEST_DB, Some(path.as_path()), |maybe_path| {
                match maybe_path {
                  Some(path) => open_and_init_test_db(path),
                  None => panic!("fell back to an in-memory cache"),
                }
              })
              .unwrap();
            let ConnectionState::Connected(conn) = state else {
              panic!("expected a connection");
            };
            conn
              .execute("insert into test values (?1)", [i.to_string()])
              .unwrap();
            conn
          })
        })
        .collect::<Vec<_>>();
      let conns = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
      for conn in &conns {
        let count: usize = conn
          .query_row("select count(*) from test", [], |row| row.get(0))
          .unwrap();
        assert_eq!(count, THREADS);
      }
    }
  }

  #[tokio::test]
  async fn failure_mode_blackhole() {
    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data");
    let db = CacheDB::from_path(&TEST_DB_BLACKHOLE, path.to_path_buf(), "1.0");
    db.ensure_connected()
      .expect("Should have created a database");

    db.execute("insert into test values (?1)", [1]).unwrap();
    let res = db
      .query_row("select * from test", [], |row| {
        Ok(row.get::<_, String>(0).unwrap())
      })
      .unwrap();
    assert_eq!(res, None);
  }

  #[tokio::test]
  async fn failure_mode_error() {
    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("data");
    let db = CacheDB::from_path(&TEST_DB_ERROR, path.to_path_buf(), "1.0");
    db.ensure_connected().expect_err("Should have failed");

    db.execute("insert into test values (?1)", [1])
      .expect_err("Should have failed");
    db.query_row("select * from test", [], |row| {
      Ok(row.get::<_, String>(0).unwrap())
    })
    .expect_err("Should have failed");
  }

  #[tokio::test]
  async fn from_path_initializes_sqlite_before_spawning() {
    // Regression test for https://github.com/denoland/deno/issues/37045:
    // `from_path()` must finish SQLite's first-time init on the calling
    // thread, so its eager-init thread never races another one into it.
    // SQLite initializes once per process, so check in a fresh process.
    const CHILD_ENV: &str = "ENDE_TEST_SQLITE_INIT_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
      let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
          "--exact",
          "cache::cache_db::tests::from_path_initializes_sqlite_before_spawning",
        ])
        .env(CHILD_ENV, "1")
        .output()
        .unwrap();
      assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
      );
      return;
    }

    let temp_dir = TempDir::new();
    let path = temp_dir.path().join("db").to_path_buf();
    let _db = CacheDB::from_path(&TEST_DB, path, "1.0");
    // SAFETY: sqlite3_config() only reads its arguments, and this process
    // runs nothing else. It fails with SQLITE_MISUSE once SQLite is
    // initialized.
    let rc = unsafe {
      rusqlite::ffi::sqlite3_config(rusqlite::ffi::SQLITE_CONFIG_MULTITHREAD)
    };
    assert_eq!(rc, rusqlite::ffi::SQLITE_MISUSE);
  }

  #[test]
  fn cache_db_hash_max_u64_value() {
    assert_same_serialize_deserialize(CacheDBHash::new(u64::MAX));
    assert_same_serialize_deserialize(CacheDBHash::new(u64::MAX - 1));
    assert_same_serialize_deserialize(CacheDBHash::new(u64::MIN));
    assert_same_serialize_deserialize(CacheDBHash::new(1));
  }

  #[test]
  fn detects_wsl1_kernel() {
    assert!(parse_wsl1_from_osrelease("4.4.0-19041-Microsoft"));
    assert!(parse_wsl1_from_osrelease("4.4.0-19041-Microsoft\n"));
    assert!(!parse_wsl1_from_osrelease(
      "5.10.16.3-microsoft-standard-WSL2"
    ));
    assert!(!parse_wsl1_from_osrelease(
      "5.15.146.1-microsoft-standard-WSL2+"
    ));
    assert!(!parse_wsl1_from_osrelease("5.15.0-91-generic"));
    assert!(!parse_wsl1_from_osrelease(""));
  }

  #[test]
  fn combined_sql_uses_truncate_on_wsl1_only() {
    let sql = TEST_DB.create_combined_sql();
    if is_wsl1() {
      assert!(sql.contains("PRAGMA journal_mode=TRUNCATE"));
      assert!(!sql.contains("PRAGMA journal_mode=WAL"));
    } else {
      assert!(sql.contains("PRAGMA journal_mode=WAL"));
      assert!(!sql.contains("PRAGMA journal_mode=TRUNCATE"));
    }
  }

  fn assert_same_serialize_deserialize(original_hash: CacheDBHash) {
    use rusqlite::ToSql;
    use rusqlite::types::FromSql;
    use rusqlite::types::ValueRef;

    let value = original_hash.to_sql().unwrap();
    match value {
      rusqlite::types::ToSqlOutput::Owned(rusqlite::types::Value::Integer(
        value,
      )) => {
        let value_ref = ValueRef::Integer(value);
        assert_eq!(
          original_hash,
          CacheDBHash::column_result(value_ref).unwrap()
        );
      }
      _ => unreachable!(),
    }
  }
}
