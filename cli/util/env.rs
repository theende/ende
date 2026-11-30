// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;

use deno_terminal::colors;

use crate::sys::CliSys;

/// (Ende only.) What an env file may not set. An env file is for the
/// variables of the user's own program; a project's `.env` mustn't change
/// how Ende itself, or a tool Ende runs, behaves. Refused variables aren't
/// set at all, so child processes (a task's `ende`, the `git` that `ende
/// publish` runs) don't get them either; they can still be set in the shell.
/// Names are matched in any case.
///
/// Every `ENDE_`, `DENO_`, `ENDERT_` and `DENORT_` name is Ende's own, and
/// refused unless it is on [`ENDE_NAMES_ALLOWED`]: a new Ende variable is
/// refused until someone checks that a project setting it is harmless.
const ENDE_PREFIXES: &[&str] = &["ENDE_", "DENO_", "ENDERT_", "DENORT_"];

/// (Ende only.) Ende's variables that a project may set, each harmless there:
/// - `ENDE_AUTH_TOKENS`, `ENDE_PUBLISH_TOKEN`: add credentials of the
///   project's own; they can't redirect the user's.
/// - `ENDE_ALLOW_*` (a prefix): can only narrow what a compiled binary may do.
/// - `ENDE_NO_COLOR`, `ENDE_NO_PROMPT`, `ENDE_NO_UPDATE_CHECK`: turn
///   something off for this run (no prompt means a refusal, not a grant).
/// - `ENDE_HTTP_TIMEOUT`, `ENDE_JOBS`: how long to wait, how many at once.
/// - `ENDE_TRACE_PERMISSIONS`, `ENDE_NO_FILTER_FRAMES`: what is printed to
///   this terminal.
///
/// Not `ENDE_LOG` or `ENDE_LOG_STYLE`: the logger starts before env files
/// load, so from one they'd do nothing; they get the warning instead.
/// - `ENDE_TEST_SANITIZE_OPS`, `ENDE_TEST_SANITIZE_RESOURCES`,
///   `ENDE_SLOW_TEST_TIMEOUT`: stricter or more verbose test runs.
///
/// The `DENO_` spellings of these are allowed too.
const ENDE_NAMES_ALLOWED: &[&str] = &[
  "ENDE_AUTH_TOKENS",
  "ENDE_PUBLISH_TOKEN",
  "ENDE_NO_COLOR",
  "ENDE_NO_PROMPT",
  "ENDE_NO_UPDATE_CHECK",
  "ENDE_HTTP_TIMEOUT",
  "ENDE_JOBS",
  "ENDE_TRACE_PERMISSIONS",
  "ENDE_NO_FILTER_FRAMES",
  "ENDE_TEST_SANITIZE_OPS",
  "ENDE_TEST_SANITIZE_RESOURCES",
  "ENDE_SLOW_TEST_TIMEOUT",
];
const ENDE_PREFIXES_ALLOWED: &[&str] = &["ENDE_ALLOW_"];

/// (Ende only.) Other prefixes that Ende, or a program it runs, reads:
/// - `LD_`, `DYLD_`: the dynamic loader, which would load native code into
///   Ende's own children (`LD_PRELOAD`, `DYLD_INSERT_LIBRARIES`);
/// - `GIT_`: git, which `ende publish` and `ende test --changed` run, and
///   whose `GIT_CONFIG_*` can name a command for it to run;
/// - `OTEL_`: telemetry, which sends what a program logs to an endpoint.
///
/// These belong to those tools, not to an app. `GITHUB_` and `SSL` names are
/// an app's too (`GITHUB_TOKEN`, `SSL_KEY_PATH`), so only the ones Ende reads
/// are refused, by name below.
const OTHER_PREFIXES_REFUSED: &[&str] = &["LD_", "DYLD_", "GIT_", "OTEL_"];

/// (Ende only.) Other names that Ende reads:
/// - folders: where Ende's cache, config (tokens file) and data
///   (localStorage) folders are;
/// - `JSR_URL`, `FULCIO_URL`, `REKOR_URL`: where `ende publish` sends a
///   package, an identity token and a signature;
/// - `DISABLE_JSR_*`: turn checks off;
/// - proxies, which see (and with a trust root, read) every request;
/// - the GitHub Actions identity, token endpoint and run details that
///   `ende publish` puts in a provenance claim;
/// - `SSLKEYLOGFILE` (writes TLS keys), and the trust roots `SSL_CERT_FILE`
///   and `SSL_CERT_DIR`;
/// - `PATHEXT`, `DEVELOPER_DIR`: which executable Windows, or Apple's
///   `xcrun` (used by `ende compile` and `ende desktop`), picks.
const OTHER_NAMES_REFUSED: &[&str] = &[
  "HOME",
  "USERPROFILE",
  "APPDATA",
  "LOCALAPPDATA",
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "XDG_CACHE_HOME",
  "JSR_URL",
  "FULCIO_URL",
  "REKOR_URL",
  "DISABLE_JSR_MANIFEST_VERIFICATION_FOR_TESTING",
  "DISABLE_JSR_PROVENANCE",
  "HTTP_PROXY",
  "HTTPS_PROXY",
  "ALL_PROXY",
  "NO_PROXY",
  "ACTIONS_ID_TOKEN_REQUEST_URL",
  "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
  "GITHUB_ACTIONS",
  "GITHUB_EVENT_NAME",
  "GITHUB_REF",
  "GITHUB_REPOSITORY",
  "GITHUB_REPOSITORY_ID",
  "GITHUB_REPOSITORY_OWNER_ID",
  "GITHUB_RUN_ATTEMPT",
  "GITHUB_RUN_ID",
  "GITHUB_SERVER_URL",
  "GITHUB_SHA",
  "GITHUB_WORKFLOW_REF",
  "RUNNER_ENVIRONMENT",
  "SSLKEYLOGFILE",
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "PATHEXT",
  "DEVELOPER_DIR",
];

/// (Ende only.) Set by Ende, in this process's environment, when an env file
/// set `ENDE_AUTH_TOKENS`: then this process and its children (which inherit
/// both) rank those tokens after the user's tokens file. An env file can't
/// set it itself (it's an `ENDE_` name).
pub const AUTH_TOKENS_FROM_ENV_FILE: &str =
  "ENDE_INTERNAL_AUTH_TOKENS_FROM_ENV_FILE";

fn is_auth_tokens_name(key: &std::ffi::OsStr) -> bool {
  let key = key.to_string_lossy().to_ascii_uppercase();
  key == "ENDE_AUTH_TOKENS" || key == "DENO_AUTH_TOKENS"
}

/// (Ende only.) Whether an env file may not set `key` (see
/// [`ENDE_PREFIXES`]).
pub fn is_refused_from_env_files(key: &str) -> bool {
  let key = key.to_ascii_uppercase();
  if ENDE_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
    // The `DENO_` spellings of the allowed names fall back to them.
    let key = match key.strip_prefix("DENO_") {
      Some(rest) => format!("ENDE_{rest}"),
      None => key,
    };
    let allowed = ENDE_NAMES_ALLOWED.contains(&key.as_str())
      || ENDE_PREFIXES_ALLOWED
        .iter()
        .any(|prefix| key.starts_with(prefix));
    return !allowed;
  }
  OTHER_PREFIXES_REFUSED
    .iter()
    .any(|prefix| key.starts_with(prefix))
    || OTHER_NAMES_REFUSED.contains(&key.as_str())
}

/// (Ende only.) Whether an env file may set `key`. When it may not, says so
/// once per variable.
pub fn may_set_from_env_file(
  key: &std::ffi::OsStr,
  file: &Path,
  log_level: Option<log::Level>,
) -> bool {
  let key = key.to_string_lossy();
  if !is_refused_from_env_files(&key) {
    return true;
  }
  static WARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());
  let mut warned = WARNED.lock().unwrap();
  let quiet = log_level.is_some_and(|level| level < log::Level::Warn);
  if !quiet && !warned.iter().any(|name| *name == key) {
    #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
    {
      eprintln!(
        "{} {key} in {} is ignored: env files can only set variables for your program, not Ende's own settings or those of the tools it runs. Set it in the shell instead.",
        colors::yellow("Warning"),
        file.display(),
      );
    }
    warned.push(key.into_owned());
  }
  false
}

pub fn resolve_cwd(
  initial_cwd: Option<&Path>,
) -> Result<Cow<'_, Path>, std::io::Error> {
  match initial_cwd {
    Some(initial_cwd) => Ok(Cow::Borrowed(initial_cwd)),
    #[allow(
      clippy::disallowed_methods,
      reason = "ok because the lint recommends using this method"
    )]
    None => std::env::current_dir().map(Cow::Owned).map_err(|err| {
      std::io::Error::new(
        err.kind(),
        format!("could not read current working directory: {err}"),
      )
    }),
  }
}

/// Like `resolve_cwd`, but falls back to a sensible default (the system
/// root) when the current working directory can't be determined — for
/// example when it has been unlinked. This matches Node.js semantics where
/// the REPL still starts even if the parent process's cwd was deleted.
pub fn resolve_cwd_or_fallback(initial_cwd: Option<&Path>) -> PathBuf {
  match resolve_cwd(initial_cwd) {
    Ok(cwd) => cwd.into_owned(),
    Err(_) => fallback_cwd(),
  }
}

fn fallback_cwd() -> PathBuf {
  if cfg!(windows) {
    // System drive root, e.g. `C:\`.
    std::env::var_os("SystemDrive")
      .map(|d| {
        let mut p = PathBuf::from(d);
        p.push("\\");
        p
      })
      .unwrap_or_else(|| PathBuf::from("C:\\"))
  } else {
    PathBuf::from("/")
  }
}

#[derive(Debug, Clone)]
struct WatchEnvTrackerInner {
  // Track all loaded variables and their values
  loaded_variables: HashSet<OsString>,
  // Track variables that are no longer present in any loaded file
  unused_variables: HashSet<OsString>,
  // Track original env vars that existed before we started
  original_env: HashMap<OsString, OsString>,
}

impl WatchEnvTrackerInner {
  fn new() -> Self {
    // Capture the original environment state
    let process_env = ende_os::ProcessEnvGuard::lock();
    let original_env: HashMap<OsString, OsString> =
      process_env.vars_os().into_iter().collect();

    Self {
      loaded_variables: Default::default(),
      unused_variables: Default::default(),
      original_env,
    }
  }
}

#[derive(Debug, Clone)]
pub struct WatchEnvTracker {
  inner: Arc<Mutex<WatchEnvTrackerInner>>,
}

// Global singleton instance
static WATCH_ENV_TRACKER: OnceLock<WatchEnvTracker> = OnceLock::new();

impl WatchEnvTracker {
  /// Get the global singleton instance
  pub fn snapshot() -> &'static WatchEnvTracker {
    WATCH_ENV_TRACKER.get_or_init(|| WatchEnvTracker {
      inner: Arc::new(Mutex::new(WatchEnvTrackerInner::new())),
    })
  }

  // Internal method that accepts an already-acquired lock to avoid deadlocks
  fn load_env_file_inner(
    &self,
    cwd: &Path,
    env_file: &str,
    log_level: Option<log::Level>,
    inner: &mut WatchEnvTrackerInner,
  ) {
    let (file_path, content) = match ende_dotenv::find_path_and_content(
      &CliSys::default(),
      cwd,
      env_file,
    ) {
      Ok(Some(result)) => result,
      Ok(None) => {
        handle_dotenv_not_found(env_file, log_level);
        return;
      }
      Err(err) => {
        handle_dotenv_io_error(&err, log_level);
        return;
      }
    };

    // Keep substitutions and the mutations they produce consistent with each
    // other while allowing file I/O to proceed without the process-env lock.
    let process_env = ende_os::ProcessEnvGuard::lock();
    match ende_dotenv::from_content_sanitized_iter_with_substitution(
      &CliSys::default(),
      &content,
    ) {
      Ok(iter) => {
        for item in iter {
          match item {
            Ok((key, value)) => {
              // Convert to OsString for consistency
              let key_os = OsString::from(key);
              let value_os = OsString::from(value);

              // Process-level env vars should always take precedence over env files.
              if inner.original_env.contains_key(&key_os) {
                #[allow(
                  clippy::print_stderr,
                  reason = "can't use log crate yet"
                )]
                if log_level.map(|l| l >= log::Level::Debug).unwrap_or(false) {
                  eprintln!(
                    "{} Variable '{}' already exists in the process environment, skipping value from '{}'",
                    colors::yellow("Debug"),
                    key_os.to_string_lossy(),
                    file_path.display()
                  );
                }
                continue;
              }

              // Check if this variable is already loaded from a previous file
              if inner.loaded_variables.contains(&key_os) {
                // Variable already exists from a previous file, skip it
                #[allow(
                  clippy::print_stderr,
                  reason = "can't use log crate yet"
                )]
                if log_level.map(|l| l >= log::Level::Debug).unwrap_or(false) {
                  eprintln!(
                    "{} Variable '{}' already loaded from '{}', skipping value from '{}'",
                    colors::yellow("Debug"),
                    key_os.to_string_lossy(),
                    inner
                      .loaded_variables
                      .get(&key_os)
                      .map(|k| k.to_string_lossy().to_string())
                      .unwrap_or_else(|| "unknown".to_string()),
                    file_path.display()
                  );
                }
                continue;
              }

              // (Ende only.)
              if !may_set_from_env_file(&key_os, &file_path, log_level) {
                continue;
              }

              // Watched env reloads run between user-code isolates. Refreshing
              // libc here is sufficient for TZ because the replacement
              // isolate has not been created yet and has no cached timezone to
              // invalidate.
              process_env.set_var(&key_os, &value_os);
              // (Ende only.)
              if is_auth_tokens_name(&key_os) {
                process_env.set_var(AUTH_TOKENS_FROM_ENV_FILE, "1");
              }

              // Track this variable
              inner.loaded_variables.insert(key_os.clone());
              inner.unused_variables.remove(&key_os);
            }
            Err(e) => {
              handle_dotenv_error(&e, &file_path, log_level);
            }
          }
        }
      }
      Err(e) => {
        handle_dotenv_error(&e, &file_path, log_level);
      }
    }
  }

  /// Clean up variables that are no longer present in any loaded file
  fn _cleanup_removed_variables(
    &self,
    inner: &mut WatchEnvTrackerInner,
    log_level: Option<log::Level>,
    process_env: &ende_os::ProcessEnvGuard,
  ) {
    for var_name in inner.unused_variables.iter() {
      // As with loading watched env values, cleanup runs before the
      // replacement isolate is created, so TZ changes do not need a V8
      // notification here.
      if !inner.original_env.contains_key(var_name) {
        process_env.remove_var(var_name);

        #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
        if log_level.map(|l| l >= log::Level::Debug).unwrap_or(false) {
          eprintln!(
            "{} Variable '{}' removed from environment as it's no longer present in any loaded file",
            colors::yellow("Debug"),
            var_name.to_string_lossy()
          );
        }
      } else {
        let original_value = inner.original_env.get(var_name).unwrap();
        process_env.set_var(var_name, original_value);

        #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
        if log_level.map(|l| l >= log::Level::Debug).unwrap_or(false) {
          eprintln!(
            "{} Variable '{}' restored to original value as it's no longer present in any loaded file",
            colors::yellow("Debug"),
            var_name.to_string_lossy()
          );
        }
      }
    }
  }

  // Load multiple env files in reverse order (later files take precedence over earlier ones)
  pub fn load_env_variables_from_env_files(
    &self,
    cwd: &Path,
    env_files: &[String],
    log_level: Option<log::Level>,
  ) {
    let mut inner = self.inner.lock().unwrap();

    inner.unused_variables = std::mem::take(&mut inner.loaded_variables);
    inner.loaded_variables = HashSet::new();

    for env_file_path in env_files.iter().rev() {
      self.load_env_file_inner(cwd, env_file_path, log_level, &mut inner);
    }

    let process_env = ende_os::ProcessEnvGuard::lock();
    self._cleanup_removed_variables(&mut inner, log_level, &process_env);
  }
}

/// (Ende only.) `default_file`: a bare `--env-file` was given, whose `.env`
/// may be missing (a warning, as upstream). Any other missing file is an
/// error.
pub fn load_env_variables_from_env_files(
  cwd: &Path,
  env_file_names: &[String],
  flags_log_level: Option<log::Level>,
  default_file: bool,
) -> Result<(), ende_core::error::AnyError> {
  let original_env_keys: HashSet<OsString> = {
    let process_env = ende_os::ProcessEnvGuard::lock();
    process_env
      .vars_os()
      .into_iter()
      .map(|(key, _)| key)
      .collect()
  };
  let mut loaded_keys = HashSet::new();

  for env_file_name in env_file_names.iter().rev() {
    let (env_file_path, content) = match ende_dotenv::find_path_and_content(
      &CliSys::default(),
      cwd,
      env_file_name,
    ) {
      Ok(Some(resolved)) => resolved,
      Ok(None) if default_file && env_file_name == ".env" => {
        handle_dotenv_not_found(env_file_name, flags_log_level);
        continue;
      }
      Ok(None) => {
        ende_core::anyhow::bail!(
          "The environment file '{env_file_name}' given to --env-file was not found."
        );
      }
      // (Ende only.) A file named explicitly must be readable too.
      Err(err) if !(default_file && env_file_name == ".env") => {
        ende_core::anyhow::bail!(
          "Couldn't read the environment file '{env_file_name}' given to --env-file: {}",
          err.source
        );
      }
      Err(err) => {
        handle_dotenv_io_error(&err, flags_log_level);
        continue;
      }
    };
    // Keep substitutions and the mutations they produce consistent with each
    // other while allowing file I/O to proceed without the process-env lock.
    let process_env = ende_os::ProcessEnvGuard::lock();
    let iter = match ende_dotenv::from_content_sanitized_iter_with_substitution(
      &sys_traits::impls::RealSys,
      &content,
    ) {
      Ok(iter) => iter,
      Err(err) => {
        handle_dotenv_error(&err, &env_file_path, flags_log_level);
        continue;
      }
    };

    for item in iter {
      let (key, value) = match item {
        Ok(pair) => pair,
        Err(error) => {
          handle_dotenv_error(&error, &env_file_path, flags_log_level);
          break;
        }
      };

      let key_os = OsString::from(key);
      if original_env_keys.contains(&key_os) || loaded_keys.contains(&key_os) {
        continue;
      }
      // (Ende only.)
      if !may_set_from_env_file(&key_os, &env_file_path, flags_log_level) {
        continue;
      }

      process_env.set_var(&key_os, value);
      // (Ende only.)
      if is_auth_tokens_name(&key_os) {
        process_env.set_var(AUTH_TOKENS_FROM_ENV_FILE, "1");
      }
      loaded_keys.insert(key_os);
    }
  }
  Ok(())
}

pub fn handle_dotenv_error(
  error: &ende_dotenv::ParseError,
  file_path: &Path,
  log_level: Option<log::Level>,
) {
  #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
  if log_level.map(|l| l >= log::Level::Info).unwrap_or(true) {
    eprintln!(
      "{} Failed parsing value '{}' at index {} within the specified environment file.\n    at {}",
      colors::yellow("Warning"),
      error.line,
      error.index,
      file_path.display(),
    )
  }
}

pub fn handle_dotenv_io_error(
  error: &ende_dotenv::FindPathAndContentError,
  log_level: Option<log::Level>,
) {
  #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
  if log_level.map(|l| l >= log::Level::Info).unwrap_or(true) {
    eprintln!(
      "{} Error reading from environment file: {}\n    at {}",
      colors::yellow("Warning"),
      error.source,
      error.path.display(),
    )
  }
}

pub fn handle_dotenv_not_found(specifier: &str, log_level: Option<log::Level>) {
  #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
  if log_level.map(|l| l >= log::Level::Info).unwrap_or(true) {
    eprintln!(
      "{} The `--env-file` flag was used, but the environment file specified '{}' was not found.",
      colors::yellow("Warning"),
      specifier,
    )
  }
}

#[cfg(test)]
mod tests {
  use super::is_refused_from_env_files as refused;

  // (Ende only.)
  #[test]
  fn env_files_cant_set_proxies_or_tool_variables_in_any_case() {
    for name in [
      "HTTP_PROXY",
      "http_proxy",
      "HTTPS_PROXY",
      "https_proxy",
      "ALL_PROXY",
      "all_proxy",
      "NO_PROXY",
      "no_proxy",
      "LD_PRELOAD",
      "ld_preload",
      "DYLD_INSERT_LIBRARIES",
      "GIT_CONFIG_COUNT",
      "git_config_key_0",
      "OTEL_EXPORTER_OTLP_ENDPOINT",
      "otel_ende",
      "SSLKEYLOGFILE",
      "SSL_CERT_FILE",
      "SSL_CERT_DIR",
      "GITHUB_ACTIONS",
      "ACTIONS_ID_TOKEN_REQUEST_URL",
      "FULCIO_URL",
      "REKOR_URL",
      "DISABLE_JSR_PROVENANCE",
      "DISABLE_JSR_MANIFEST_VERIFICATION_FOR_TESTING",
      "HOME",
      "XDG_DATA_HOME",
      "JSR_URL",
      "PATHEXT",
    ] {
      assert!(refused(name), "{name}");
    }
  }

  // (Ende only.) Ende's own: refused unless allowed, a new one included.
  #[test]
  fn env_files_cant_set_ende_variables_unless_allowed() {
    for name in [
      "ENDE_DIR",
      "ENDE_CERT",
      "DENO_CERT",
      "ENDE_TLS_CA_STORE",
      "ENDE_V8_FLAGS",
      "ENDE_PERMISSION_BROKER_PATH",
      "ENDERT_BIN",
      "DENORT_BIN",
      "ENDERT_DESKTOP_BIN",
      "ENDE_CACHE_LSC_ENDPOINT",
      "ENDE_UNSTABLE_CONTROL_SOCK",
      "ENDE_UNSTABLE_SLOPPY_IMPORTS",
      "ENDE_SOMETHING_NEW",
      "ENDE_LOG",
      "DENO_LOG",
      "ende_dir",
    ] {
      assert!(refused(name), "{name}");
    }
    for name in [
      "ENDE_AUTH_TOKENS",
      "ENDE_PUBLISH_TOKEN",
      "ENDE_ALLOW_READ",
      "ENDE_NO_COLOR",
      "DENO_NO_PROMPT",
      "ENDE_HTTP_TIMEOUT",
      "ENDE_JOBS",
      "GITHUB_TOKEN",
      "SSL_KEY_PATH",
      "FOO",
      "DATABASE_URL",
      "PORT",
      "TZ",
    ] {
      assert!(!refused(name), "{name}");
    }
  }
}
