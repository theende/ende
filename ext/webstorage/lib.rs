// Copyright 2018-2026 the Deno authors. MIT license.

// NOTE to all: use **cached** prepared statements when interfacing with SQLite.

use std::path::PathBuf;

use ende_core::GarbageCollected;
use ende_core::OpState;
use ende_core::op2;
pub use rusqlite;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::params;

#[derive(Debug, thiserror::Error, deno_error::JsError)]
pub enum WebStorageError {
  #[class("DOMExceptionNotSupportedError")]
  #[error("LocalStorage is not supported in this context.")]
  ContextNotSupported,
  #[class(generic)]
  #[error(transparent)]
  Sqlite(#[from] rusqlite::Error),
  #[class(inherit)]
  #[error(transparent)]
  Io(std::io::Error),
  #[class("DOMExceptionQuotaExceededError")]
  #[error("Exceeded maximum storage size")]
  StorageExceeded,
}

#[derive(Clone)]
struct OriginStorageDir(PathBuf);

const MAX_STORAGE_BYTES: usize = 10 * 1024 * 1024;

ende_core::extension!(ende_webstorage,
  deps = [ ende_webidl, ende_web ],
  ops = [
    op_webstorage_iterate_keys,
  ],
  objects = [
    Storage
  ],
  lazy_loaded_js = [ "01_webstorage.js" ],
  options = {
      origin_storage_dir: Option<PathBuf>
  },
  state = |state, options| {
    if let Some(origin_storage_dir) = options.origin_storage_dir {
      state.put(OriginStorageDir(origin_storage_dir));
    }
  },
);

struct LocalStorage(Connection);
struct SessionStorage(Connection);

fn get_webstorage(
  state: &mut OpState,
  persistent: bool,
) -> Result<&Connection, WebStorageError> {
  let conn = if persistent {
    if state.try_borrow::<LocalStorage>().is_none() {
      let path = state
        .try_borrow::<OriginStorageDir>()
        .ok_or(WebStorageError::ContextNotSupported)?;
      create_private_dir_all(&path.0).map_err(WebStorageError::Io)?;
      let conn = Connection::open(path.0.join("local_storage"))?;
      // Enable write-ahead-logging and tweak some other stuff.
      let initial_pragmas = "
        -- enable write-ahead-logging mode
        PRAGMA journal_mode=WAL;
        PRAGMA synchronous=NORMAL;
        PRAGMA temp_store=memory;
        PRAGMA page_size=4096;
        PRAGMA mmap_size=6000000;
        PRAGMA optimize;
      ";

      conn.execute_batch(initial_pragmas)?;
      conn.set_prepared_statement_cache_capacity(128);
      init_schema(&conn)?;
      state.put(LocalStorage(conn));
    }

    &state.borrow::<LocalStorage>().0
  } else {
    if state.try_borrow::<SessionStorage>().is_none() {
      let conn = Connection::open_in_memory()?;
      init_schema(&conn)?;
      state.put(SessionStorage(conn));
    }

    &state.borrow::<SessionStorage>().0
  };

  Ok(conn)
}

/// (Ende only.) Creates the tables, and keeps the quota cheap to check: the
/// `data_size` row holds the UTF-8 bytes of every key and value, kept up to
/// date by triggers, so `setItem` doesn't have to scan the table (it used to
/// sum the table's pages through `dbstat` on every call, which made filling
/// the storage quadratic).
///
/// The triggers live in the database, so every connection to it keeps the
/// total right, other processes on the same origin included. `INSERT OR
/// REPLACE` doesn't fire delete triggers (unless `recursive_triggers` is on,
/// which it never is here), so the `BEFORE INSERT` trigger takes off the size
/// of the row a replace will remove.
///
/// Databases made before the triggers existed get them here, with the total
/// worked out from the rows they hold. It all happens in one transaction, and
/// running it again changes nothing.
fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
  let tx = rusqlite::Transaction::new_unchecked(
    conn,
    rusqlite::TransactionBehavior::Immediate,
  )?;
  tx.execute_batch(
    "
    CREATE TABLE IF NOT EXISTS data (key VARCHAR UNIQUE, value VARCHAR);
    CREATE TABLE IF NOT EXISTS data_size (
      id INTEGER PRIMARY KEY CHECK (id = 0),
      bytes INTEGER NOT NULL
    );
    INSERT INTO data_size (id, bytes)
      SELECT 0, (
        SELECT coalesce(
          sum(length(CAST(key AS BLOB)) + length(CAST(value AS BLOB))),
          0
        ) FROM data
      )
      WHERE NOT EXISTS (SELECT 1 FROM data_size);
    CREATE TRIGGER IF NOT EXISTS data_size_before_insert
      BEFORE INSERT ON data BEGIN
        UPDATE data_size SET bytes = bytes - coalesce((
          SELECT length(CAST(key AS BLOB)) + length(CAST(value AS BLOB))
          FROM data WHERE key = NEW.key
        ), 0) WHERE id = 0;
      END;
    CREATE TRIGGER IF NOT EXISTS data_size_after_insert
      AFTER INSERT ON data BEGIN
        UPDATE data_size SET bytes = bytes
          + length(CAST(NEW.key AS BLOB)) + length(CAST(NEW.value AS BLOB))
          WHERE id = 0;
      END;
    CREATE TRIGGER IF NOT EXISTS data_size_after_update
      AFTER UPDATE ON data BEGIN
        UPDATE data_size SET bytes = bytes
          - length(CAST(OLD.key AS BLOB)) - length(CAST(OLD.value AS BLOB))
          + length(CAST(NEW.key AS BLOB)) + length(CAST(NEW.value AS BLOB))
          WHERE id = 0;
      END;
    CREATE TRIGGER IF NOT EXISTS data_size_after_delete
      AFTER DELETE ON data BEGIN
        UPDATE data_size SET bytes = bytes
          - length(CAST(OLD.key AS BLOB)) - length(CAST(OLD.value AS BLOB))
          WHERE id = 0;
      END;
    ",
  )?;
  tx.commit()
}

/// (Ende only.) Stores `key` if the total stays under the quota, counting
/// the item it replaces as freed. The check and the write share one write
/// transaction, so two processes can't both fit an item into the same room.
fn set_item(
  conn: &Connection,
  key: &str,
  value: &str,
) -> Result<(), WebStorageError> {
  size_check(key.len() + value.len())?;

  let tx = rusqlite::Transaction::new_unchecked(
    conn,
    rusqlite::TransactionBehavior::Immediate,
  )?;
  let used: i64 = tx
    .prepare_cached("SELECT bytes FROM data_size WHERE id = 0")?
    .query_row(params![], |row| row.get(0))?;
  let replaced: i64 = tx
    .prepare_cached(
      "SELECT length(CAST(key AS BLOB)) + length(CAST(value AS BLOB)) FROM data WHERE key = ?",
    )?
    .query_row(params![key], |row| row.get(0))
    .optional()?
    .unwrap_or(0);

  let other = usize::try_from(used - replaced).unwrap_or(0);
  size_check(other + key.len() + value.len())?;

  tx.prepare_cached("INSERT OR REPLACE INTO data (key, value) VALUES (?, ?)")?
    .execute(params![key, value])?;
  tx.commit()?;

  Ok(())
}

#[inline]
fn size_check(input: usize) -> Result<(), WebStorageError> {
  if input >= MAX_STORAGE_BYTES {
    return Err(WebStorageError::StorageExceeded);
  }

  Ok(())
}

struct Storage {
  persistent: bool,
}

// SAFETY: we're sure this can be GCed
unsafe impl GarbageCollected for Storage {
  fn trace(&self, _visitor: &mut ende_core::v8::cppgc::Visitor) {}

  fn get_name(&self) -> &'static std::ffi::CStr {
    c"Storage"
  }
}

#[op2]
impl Storage {
  #[constructor]
  #[cppgc]
  fn new(persistent: bool) -> Storage {
    Storage { persistent }
  }

  #[getter]
  #[smi]
  fn length(&self, state: &mut OpState) -> Result<u32, WebStorageError> {
    let conn = get_webstorage(state, self.persistent)?;

    let mut stmt = conn.prepare_cached("SELECT COUNT(*) FROM data")?;
    let length: u32 = stmt.query_row(params![], |row| row.get(0))?;

    Ok(length)
  }

  #[required(1)]
  #[string]
  fn key(
    &self,
    state: &mut OpState,
    #[smi] index: u32,
  ) -> Result<Option<String>, WebStorageError> {
    let conn = get_webstorage(state, self.persistent)?;

    let mut stmt =
      conn.prepare_cached("SELECT key FROM data LIMIT 1 OFFSET ?")?;

    let key: Option<String> = stmt
      .query_row(params![index], |row| row.get(0))
      .optional()?;

    Ok(key)
  }

  #[fast]
  #[required(2)]
  fn set_item(
    &self,
    state: &mut OpState,
    #[string] key: &str,
    #[string] value: &str,
  ) -> Result<(), WebStorageError> {
    let conn = get_webstorage(state, self.persistent)?;
    set_item(conn, key, value)
  }

  #[required(1)]
  #[string]
  fn get_item(
    &self,
    state: &mut OpState,
    #[string] key: &str,
  ) -> Result<Option<String>, WebStorageError> {
    let conn = get_webstorage(state, self.persistent)?;

    let mut stmt =
      conn.prepare_cached("SELECT value FROM data WHERE key = ?")?;
    let val = stmt.query_row(params![key], |row| row.get(0)).optional()?;

    Ok(val)
  }

  #[fast]
  #[required(1)]
  fn remove_item(
    &self,
    state: &mut OpState,
    #[string] key: &str,
  ) -> Result<(), WebStorageError> {
    let conn = get_webstorage(state, self.persistent)?;

    let mut stmt = conn.prepare_cached("DELETE FROM data WHERE key = ?")?;
    stmt.execute(params![key])?;

    Ok(())
  }

  #[fast]
  fn clear(&self, state: &mut OpState) -> Result<(), WebStorageError> {
    let conn = get_webstorage(state, self.persistent)?;

    let mut stmt = conn.prepare_cached("DELETE FROM data")?;
    stmt.execute(params![])?;

    Ok(())
  }
}

#[op2]
fn op_webstorage_iterate_keys(
  #[cppgc] storage: &Storage,
  state: &mut OpState,
) -> Result<Vec<String>, WebStorageError> {
  let conn = get_webstorage(state, storage.persistent)?;

  let mut stmt = conn.prepare_cached("SELECT key FROM data")?;
  let keys = stmt
    .query_map(params![], |row| row.get::<_, String>(0))?
    .map(|r| r.unwrap())
    .collect();

  Ok(keys)
}

/// (Ende only.) Like `create_dir_all`, but the folders it creates can be
/// opened by their owner only (0700 on Unix): they hold app data.
#[allow(
  clippy::disallowed_methods,
  reason = "web storage manages its own directory"
)]
fn create_private_dir_all(path: &std::path::Path) -> std::io::Result<()> {
  let mut builder = std::fs::DirBuilder::new();
  builder.recursive(true);
  #[cfg(unix)]
  std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
  builder.create(path)
}

#[cfg(test)]
mod tests {
  use super::*;

  /// A `local_storage` file in a folder of its own, removed when dropped.
  struct TempDb(PathBuf);

  impl TempDb {
    #[allow(
      clippy::disallowed_methods,
      reason = "test scratch folder, not app data"
    )]
    fn new(name: &str) -> TempDb {
      let dir = std::env::temp_dir().join(format!(
        "ende_webstorage_test_{}_{name}",
        std::process::id()
      ));
      let _ = std::fs::remove_dir_all(&dir);
      create_private_dir_all(&dir).unwrap();
      TempDb(dir)
    }

    /// A new connection, as another process would open one.
    fn open(&self) -> Connection {
      Connection::open(self.0.join("local_storage")).unwrap()
    }
  }

  impl Drop for TempDb {
    #[allow(
      clippy::disallowed_methods,
      reason = "test scratch folder, not app data"
    )]
    fn drop(&mut self) {
      let _ = std::fs::remove_dir_all(&self.0);
    }
  }

  fn stored_bytes(conn: &Connection) -> i64 {
    conn
      .query_row("SELECT bytes FROM data_size WHERE id = 0", [], |row| {
        row.get(0)
      })
      .unwrap()
  }

  fn counted_bytes(conn: &Connection) -> i64 {
    let mut stmt = conn.prepare("SELECT key, value FROM data").unwrap();
    stmt
      .query_map([], |row| {
        Ok(row.get::<_, String>(0)?.len() + row.get::<_, String>(1)?.len())
      })
      .unwrap()
      .map(|len| len.unwrap() as i64)
      .sum()
  }

  #[test]
  fn migrates_database_with_old_schema() {
    let db = TempDb::new("migrate");
    {
      let old = db.open();
      old
        .execute_batch(
          "PRAGMA journal_mode=WAL;
          CREATE TABLE IF NOT EXISTS data (key VARCHAR UNIQUE, value VARCHAR);
          INSERT INTO data VALUES ('a', '1'), ('ключ', 'värde'), ('k😀', 'v');",
        )
        .unwrap();
    }

    let conn = db.open();
    init_schema(&conn).unwrap();
    let expected = (1 + 1) + (8 + 6) + (5 + 1);
    assert_eq!(stored_bytes(&conn), expected);
    assert_eq!(counted_bytes(&conn), expected);

    // Running it again, from another connection too, changes nothing.
    init_schema(&conn).unwrap();
    init_schema(&db.open()).unwrap();
    assert_eq!(stored_bytes(&conn), expected);
    let triggers: i64 = conn
      .query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'trigger'",
        [],
        |row| row.get(0),
      )
      .unwrap();
    assert_eq!(triggers, 4);
    let size_rows: i64 = conn
      .query_row("SELECT count(*) FROM data_size", [], |row| row.get(0))
      .unwrap();
    assert_eq!(size_rows, 1);
  }

  #[test]
  fn size_follows_changes_from_another_connection() {
    let db = TempDb::new("other_connection");
    let one = db.open();
    let two = db.open();
    init_schema(&one).unwrap();
    init_schema(&two).unwrap();

    set_item(&two, "key", "value").unwrap();
    set_item(&two, "key", "a longer value").unwrap();
    set_item(&two, "ключ", "värde").unwrap();
    assert_eq!(stored_bytes(&one), (3 + 14) + (8 + 6));
    assert_eq!(stored_bytes(&one), counted_bytes(&one));

    // Writers that skip set_item: a plain replace, an update, a delete.
    two
      .execute("INSERT OR REPLACE INTO data VALUES ('key', 'v')", [])
      .unwrap();
    assert_eq!(stored_bytes(&one), counted_bytes(&one));
    two
      .execute("UPDATE data SET value = 'longer' WHERE key = 'ключ'", [])
      .unwrap();
    assert_eq!(stored_bytes(&one), counted_bytes(&one));
    two
      .execute("DELETE FROM data WHERE key = 'key'", [])
      .unwrap();
    assert_eq!(stored_bytes(&one), 8 + 6);
    two.execute("DELETE FROM data", []).unwrap();
    assert_eq!(stored_bytes(&one), 0);
  }

  #[test]
  fn quota_is_shared_between_connections() {
    let db = TempDb::new("shared_quota");
    let one = db.open();
    let two = db.open();
    init_schema(&one).unwrap();
    init_schema(&two).unwrap();

    let big = "x".repeat(MAX_STORAGE_BYTES - 100);
    set_item(&one, "big", &big).unwrap();
    let small = "y".repeat(200);
    assert!(matches!(
      set_item(&two, "small", &small),
      Err(WebStorageError::StorageExceeded)
    ));
    // Replacing counts the old value as freed.
    set_item(&two, "big", &small).unwrap();
    set_item(&one, "small", &small).unwrap();
    assert_eq!(stored_bytes(&two), (3 + 200) + (5 + 200));
  }
}
