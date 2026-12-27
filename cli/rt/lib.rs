// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::env;
use std::sync::Arc;

use deno_terminal::colors;
use ende_core::error::AnyError;
use ende_lib::util::result::js_error_downcast_ref;
use ende_lib::version::otel_runtime_config;
use ende_runtime::ende_telemetry::OtelConfig;
use ende_runtime::fmt_errors::format_js_error;
use ende_runtime::tokio_util::create_and_run_current_thread_with_maybe_metrics;
use indexmap::IndexMap;

use self::binary::extract_standalone;
use self::file_system::EndeRtSys;

pub mod binary;
mod code_cache;
pub mod desktop;
pub mod file_system;
pub mod hmr;
mod hot;
pub mod run;

pub fn unstable_exit_cb(feature: &str, api_name: &str) {
  log::error!(
    "Unstable API '{api_name}'. The `--unstable-{}` flag must be provided.",
    feature
  );
  ende_runtime::exit(70);
}

fn exit_with_message(message: &str, code: i32) -> ! {
  log::error!(
    "{}: {}",
    colors::red_bold("error"),
    message.trim_start_matches("error: ")
  );
  ende_runtime::exit(code);
}

fn unwrap_or_exit<T>(result: Result<T, AnyError>) -> T {
  match result {
    Ok(value) => value,
    Err(error) => {
      let error_string = match js_error_downcast_ref(&error) {
        Some(js_error) => format_js_error(js_error, None),
        None => format!("{:?}", error),
      };

      exit_with_message(&error_string, 1);
    }
  }
}

/// Puts the env file's variables, embedded in the program, into the process
/// environment.
///
/// # Safety
///
/// No other thread may read or write the environment while this runs
/// (`setenv` races with `getenv`, including inside libc, V8 and TLS
/// libraries).
pub unsafe fn load_env_vars(env_vars: &IndexMap<String, String>) {
  use ende_cache_dir::file_fetcher::ENV_FILE_AUTH_TOKENS;
  use ende_cache_dir::file_fetcher::auth_tokens_name_rank;
  use ende_cache_dir::file_fetcher::join_env_file_auth_tokens;

  // (Ende only.) Token entries go into `ENV_FILE_AUTH_TOKENS`, as when
  // `ende` loads an env file, so an `ende` this program runs ranks them
  // after the user's. By the rank of their name.
  let mut auth_tokens: [Vec<&str>; 2] = Default::default();
  // (Ende only.) Decided before any is set, against what the program
  // started with, under either spelling (see
  // `ende_env::either_spelling_is_set`).
  let mut to_set = Vec::new();
  env_vars.iter().for_each(|env_var| {
    if let Some(rank) = auth_tokens_name_rank(env_var.0) {
      auth_tokens[rank].push(env_var.1);
      return;
    }
    // Windows looks names up in any case itself.
    if !ende_env::either_spelling_is_set(env_var.0, cfg!(windows), |name| {
      env::var(name).is_ok()
    }) {
      to_set.push(env_var);
    }
  });
  for env_var in to_set {
    // SAFETY: the caller guarantees no other thread uses the environment.
    unsafe { std::env::set_var(env_var.0, env_var.1) };
  }
  // (Ende only.) What this program's parent passed down comes first.
  let inherited = env::var(ENV_FILE_AUTH_TOKENS).ok();
  if let Some(value) = join_env_file_auth_tokens(
    inherited.as_deref(),
    auth_tokens.into_iter().flatten(),
  ) {
    // SAFETY: the caller guarantees no other thread uses the environment.
    unsafe { std::env::set_var(ENV_FILE_AUTH_TOKENS, value) };
  }
}

#[inline(always)]
pub fn main() {
  // (Ende only.) Colour as `ende` decides it, from the environment and the
  // terminal. A compiled binary passes all of its arguments to the program,
  // so there is no `--no-color` to read.
  ende_runtime::color_settings::apply(false);
  init_logging(None, None);

  // Enable ANSI virtual terminal processing on Windows consoles that don't
  // do so by default (e.g. Windows Server / classic conhost), so that
  // compiled binaries render colored output instead of raw escape codes.
  // This mirrors the setup done in the main `ende` binary entrypoint.
  #[cfg(windows)]
  colors::enable_ansi(); // For Windows 10

  ende_runtime::ende_permissions::mark_standalone();

  rustls::crypto::aws_lc_rs::default_provider()
    .install_default()
    .unwrap();

  let args: Vec<_> = env::args_os().collect();
  let standalone = extract_standalone(Cow::Owned(args));
  // (Ende only.) Before the runtime and telemetry, which start threads: this
  // is the last point at which this process has only one. Telemetry then
  // reads the env file's variables too, as `ende run --env-file` does.
  if let Ok(data) = &standalone {
    // SAFETY: this process has only one thread so far. The tokio runtime
    // and telemetry, which start threads, come after.
    unsafe { load_env_vars(&data.metadata.env_vars_from_env_file) };
  }
  let future = async move {
    match standalone {
      Ok(data) => {
        let sys = if data.metadata.self_extracting.is_some() {
          binary::extract_vfs_to_disk(&data.vfs, &data.root_path)?;
          EndeRtSys::new_self_extracting(data.vfs.clone())
        } else {
          EndeRtSys::new(data.vfs.clone())
        };
        ende_runtime::ende_telemetry::init(
          &sys,
          otel_runtime_config(),
          data.metadata.otel_config.clone(),
        )?;
        init_logging(
          data.metadata.log_level,
          Some(data.metadata.otel_config.clone()),
        );
        let exit_code = run::run(Arc::new(sys.clone()), sys, data).await?;
        ende_runtime::exit(exit_code);
      }
      Err(err) => Err(err),
    }
  };

  unwrap_or_exit::<()>(create_and_run_current_thread_with_maybe_metrics(
    future,
  ));
}

pub fn init_logging(
  maybe_level: Option<log::Level>,
  otel_config: Option<OtelConfig>,
) {
  ende_lib::util::logger::init(ende_lib::util::logger::InitLoggingOptions {
    maybe_level,
    otel_config,
    on_log_start: || {},
    on_log_end: || {},
  })
}

#[cfg(test)]
mod tests {
  use indexmap::IndexMap;

  use super::load_env_vars;

  // (Ende only.) An embedded env file can't set the other spelling of a
  // name Ende reads with the `DENO_` fallback when the program started
  // with it, but `ENDE_ALLOW_*`, read under that name only, still narrows.
  // Names no other test uses.
  #[test]
  fn embedded_env_vars_cant_set_the_other_spelling() {
    // SAFETY: names no other test reads or writes.
    unsafe {
      std::env::set_var("DENO_TESTONLY_RT_A", "user");
      std::env::set_var("ENDE_TESTONLY_RT_B", "user");
      std::env::set_var("DENO_ALLOW_TESTONLY_RT_D", "user");
    }
    let env_vars = IndexMap::from([
      ("ENDE_TESTONLY_RT_A".to_string(), "project".to_string()),
      ("DENO_TESTONLY_RT_B".to_string(), "project".to_string()),
      ("ENDE_TESTONLY_RT_C".to_string(), "project".to_string()),
      (
        "ENDE_ALLOW_TESTONLY_RT_D".to_string(),
        "project".to_string(),
      ),
    ]);
    // SAFETY: names no other test reads or writes.
    unsafe { load_env_vars(&env_vars) };
    assert_eq!(std::env::var_os("ENDE_TESTONLY_RT_A"), None);
    assert_eq!(std::env::var_os("DENO_TESTONLY_RT_B"), None);
    assert_eq!(
      std::env::var("ENDE_TESTONLY_RT_C").as_deref(),
      Ok("project")
    );
    assert_eq!(
      std::env::var("ENDE_ALLOW_TESTONLY_RT_D").as_deref(),
      Ok("project")
    );
  }
}
