// Copyright 2018-2026 the Deno authors. MIT license.
#![allow(dead_code, reason = "conversion functions used by the ende CLI crate")]

//! Converts a raw `ParseResult` into the typed `Flags` struct.
//!
//! Each subcommand has a dedicated conversion function that extracts
//! the relevant parsed arguments and builds the corresponding
//! `EndeSubcommand` variant plus any shared `Flags` fields.

use std::net::IpAddr;
use std::net::SocketAddr;
use std::net::ToSocketAddrs;
use std::num::NonZeroU8;
use std::num::NonZeroU32;
use std::num::NonZeroUsize;

use ende_permissions::SysDescriptor;

use crate::error::CliError;
use crate::error::CliErrorKind;
use crate::flags::*;
use crate::types::CommandDef;
use crate::types::ParseResult;

type UnstableFeatureEntry = (&'static str, Option<fn(&mut UnstableConfig)>);

/// Parse an `--inspect*` address.
///
/// Accepts a bare port (`9229`), a bare `:port`, a bare IP (`192.168.0.1`), a
/// full `host:port`, and hostnames (`localhost`, `localhost:0`). Hostnames are
/// resolved via DNS so Node's `--inspect=localhost:0` syntax works; IPv4
/// results are preferred when the resolver returns both families, matching
/// Node.
fn parse_socket_addr(s: &str) -> Result<SocketAddr, CliError> {
  const DEFAULT_HOST: IpAddr =
    IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1));
  const DEFAULT_PORT: u16 = 9229;

  fn invalid(message: String) -> CliError {
    CliError::new(CliErrorKind::InvalidValue, message)
  }

  fn parse_port(port: &str) -> Result<u16, CliError> {
    port
      .parse::<u16>()
      .map_err(|_| invalid(format!("Invalid inspector port '{port}'")))
  }

  fn resolve_host(host: &str) -> Result<IpAddr, CliError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
      return Ok(ip);
    }
    let addrs = (host, 0u16)
      .to_socket_addrs()
      .map_err(|e| invalid(format!("Invalid inspector host '{host}': {e}")))?
      .collect::<Vec<_>>();
    addrs
      .iter()
      .find(|a| a.is_ipv4())
      .or_else(|| addrs.first())
      .map(|a| a.ip())
      .ok_or_else(|| {
        invalid(format!("Could not resolve inspector host '{host}'"))
      })
  }

  if s.is_empty() {
    return Err(invalid("Inspector address cannot be empty".to_string()));
  }

  if let Some(port_part) = s.strip_prefix(':') {
    let port = if port_part.is_empty() {
      DEFAULT_PORT
    } else {
      parse_port(port_part)?
    };
    return Ok(SocketAddr::new(DEFAULT_HOST, port));
  }

  if s.contains(':') {
    // A bare IPv6 address (`::1`) or a full `host:port`.
    if let Ok(addr) = s.parse::<SocketAddr>() {
      return Ok(addr);
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
      return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }

    let (host_part, port_part) = s
      .rsplit_once(':')
      .ok_or_else(|| invalid(format!("Invalid inspector address '{s}'")))?;
    let port = if port_part.is_empty() {
      DEFAULT_PORT
    } else {
      parse_port(port_part)?
    };
    return Ok(SocketAddr::new(resolve_host(host_part)?, port));
  }

  if s.chars().all(|c| c.is_ascii_digit()) {
    return Ok(SocketAddr::new(DEFAULT_HOST, parse_port(s)?));
  }

  Ok(SocketAddr::new(resolve_host(s)?, DEFAULT_PORT))
}

// ============================================================
// High-level API
// ============================================================

/// Parse command-line arguments and convert directly to `Flags`.
/// This is the main entry point matching Ende's `flags_from_vec`.
pub fn flags_from_vec(args: Vec<String>) -> Result<Flags, CliError> {
  // Strip a trailing `\r` from each argument so that a shebang in a script
  // saved with CRLF line endings (e.g. `#!/usr/bin/env -S ende run -A\r`)
  // doesn't poison the final shebang argument with a stray carriage return.
  let args: Vec<String> = args
    .into_iter()
    .map(|mut a| {
      if a.ends_with('\r') {
        a.pop();
      }
      a
    })
    .collect();
  let mut parsed = crate::parse::parse(&crate::defs::ENDE_ROOT, &args)?;
  init_flags_after_dir(&mut parsed)?;

  // If --help was set, generate help text. (Ende only.) Before any other
  // check, so help wins; `--help=<CONTEXT>` takes `unstable` or `full`.
  if let Some(values) = parsed.get_many("help") {
    let context = crate::help::HelpContext::from_values(values)?;
    let root = &crate::defs::ENDE_ROOT;
    let cmd = if let Some(ref sub) = parsed.subcommand {
      root.find_subcommand(sub).unwrap_or(root)
    } else {
      root
    };
    let help_text =
      crate::help::render_help_for(cmd, context, crate::help::help_width());
    let mut flags = Flags::default();
    global_args_parse(&parsed, &mut flags);
    flags.subcommand = EndeSubcommand::Help(HelpFlags { help: help_text });
    return Ok(flags);
  }

  lock_path_without_equals(&parsed, &args)?;
  // (Ende only.) See `ParseResult::script_after_double_dash`.
  if parsed.subcommand.is_none()
    && let Some(script) = parsed.get_one("script_arg")
  {
    let double_dash = args.iter().skip(1).position(|arg| arg == "--");
    let script_at = args.iter().skip(1).position(|arg| arg == script);
    parsed.script_after_double_dash =
      matches!((double_dash, script_at), (Some(dash), Some(at)) if dash < at);
  }

  // If --version was set at the root level (not as a subcommand flag like
  // `upgrade --version <value>`), return DisplayVersion.
  // Check: version is present, no subcommand OR subcommand doesn't have its
  // own --version flag that takes a value.
  if parsed.get_bool("version") && parsed.get_one("version").is_none() {
    return Err(CliError::new(CliErrorKind::DisplayVersion, "version"));
  }

  convert(parsed)
}

// ============================================================
// Main entry point
// ============================================================

/// Convert a raw `ParseResult` into a fully typed `Flags`.
pub fn convert(result: ParseResult) -> Result<Flags, CliError> {
  let mut flags = Flags::default();

  // Global flags (log-level, quiet)
  global_args_parse(&result, &mut flags);

  // (Ende only.) A short flag that moved still works, for a release.
  if flags
    .log_level
    .is_none_or(|level| level >= log::Level::Warn)
  {
    for (short, long) in &result.deprecated_shorts {
      // use eprintln instead of log::warn because logging hasn't been initialized yet
      #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
      {
        eprintln!(
          "{} `-{short}` for `--{long}` is deprecated and will stop working in a later release; use `--{long}`.",
          ende_runtime::colors::yellow("Warning")
        );
      }
    }
  }

  // --env-file is accepted globally; parse it here so every subcommand that
  // supports it picks it up (no-op when absent).
  env_file_arg_parse(&result, &mut flags);

  // Unstable feature flags (applies to all subcommands)
  unstable_args_parse(&result, &mut flags);

  match result.subcommand.as_deref() {
    Some("run") => run_parse(&result, &mut flags, false)?,
    Some("watch") => run_parse(&result, &mut flags, true)?,
    Some("serve") => serve_parse(&result, &mut flags)?,
    Some("eval") => eval_parse(&result, &mut flags)?,
    Some("fmt") => fmt_parse(&result, &mut flags),
    Some("lint") => lint_parse(&result, &mut flags),
    Some("test") => test_parse(&result, &mut flags)?,
    Some("upgrade") => upgrade_parse(&result, &mut flags)?,
    Some("cache") => cache_parse(&result, &mut flags),
    Some("check") => check_parse(&result, &mut flags),
    Some("info") => info_parse(&result, &mut flags),
    Some("doc") => doc_parse(&result, &mut flags)?,
    Some("task") => task_parse(&result, &mut flags)?,
    Some("bench") => bench_parse(&result, &mut flags)?,
    Some("compile") => compile_parse(&result, &mut flags)?,
    Some("coverage") => coverage_parse(&result, &mut flags)?,
    Some("repl") => repl_parse(&result, &mut flags, false)?,
    Some("install" | "i") => install_parse(&result, &mut flags)?,
    Some("uninstall") => uninstall_parse(&result, &mut flags),
    Some("completions") => completions_parse(&result, &mut flags),
    Some("init") => init_parse(&result, &mut flags)?,
    Some("create") => create_parse(&result, &mut flags)?,
    Some("publish") => publish_parse(&result, &mut flags),
    Some("add") => add_parse(&result, &mut flags),
    Some("remove" | "rm") => remove_parse(&result, &mut flags),
    Some("outdated") => outdated_parse(&result, &mut flags, false),
    Some("update") => outdated_parse(&result, &mut flags, true),
    Some("clean") => clean_parse(&result, &mut flags),
    Some("list") => list_parse(&result, &mut flags),
    Some("link") => link_parse(&result, &mut flags),
    Some("unlink") => unlink_parse(&result, &mut flags),
    Some("types") => types_parse(&mut flags),
    Some("lsp") => lsp_parse(&mut flags),
    Some("vendor") => vendor_parse(&mut flags),
    Some("why") => why_parse(&result, &mut flags),
    Some("grants" | "audit") => grants_parse(&result, &mut flags)?,
    Some("transpile") => transpile_parse(&result, &mut flags),
    Some("bump-version") => bump_version_parse(&result, &mut flags)?,
    Some("ci") => ci_parse(&result, &mut flags),
    Some("desktop") => desktop_parse(&result, &mut flags)?,
    Some("x") => x_parse(&result, &mut flags)?,
    Some("json_reference") => json_reference_parse(&mut flags),
    Some("help") => help_subcommand_parse(&result, &mut flags)?,
    None => default_parse(&result, &mut flags)?,
    Some(other) => {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        format!("Unknown subcommand: {other}"),
      ));
    }
  }

  // Validate --location scheme (must be http/https), mirroring clap's
  // location value_parser. No-op when `--location` was not provided.
  if let Some(loc) = result.get_one("location") {
    let url = ende_core::url::Url::parse(loc).map_err(|_| {
      CliError::new(CliErrorKind::InvalidValue, "Failed to parse URL")
    })?;
    if !["http", "https"].contains(&url.scheme()) {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        "Expected protocol \"http\" or \"https\"",
      ));
    }
  }

  // Validate permission args
  validate_permission_args(&result, &flags)?;

  // Trailing args go into flags.argv (unless already handled by the subcommand)
  let handled_trailing = matches!(
    result.subcommand.as_deref(),
    Some("create")
      | Some("init")
      | Some("compile")
      | Some("install")
      | Some("i")
  );
  if !result.trailing.is_empty() && !handled_trailing {
    flags.argv.extend(result.trailing.iter().cloned());
  }

  Ok(flags)
}

// ============================================================
// Default (no subcommand)
// ============================================================

/// Subcommands Ende removed. Report them as unknown subcommands instead of
/// trying to run a file with that name.
const REMOVED_SUBCOMMANDS: &[&str] = &[
  "bundle",
  "approve-scripts",
  "approve-builds",
  "pack",
  "jupyter",
  "deploy",
  "sandbox",
];

/// Flags Ende removed. Passing one reports that it is not supported instead of
/// suggesting a similarly named flag (e.g. `--unstable-kv` -> `--unstable-fs`).
const REMOVED_FLAGS: &[&str] = &[
  "--unstable-kv",
  "--unstable-bundle",
  "--unstable-byonm",
  "--unstable-bare-node-builtins",
  "--unstable-detect-cjs",
  "--unstable-npm-lazy-caching",
  "--unstable-node-globals",
  "--unstable-tsgo",
  "--tunnel",
  "--connected",
  "--node-modules-dir",
  "--node-modules-linker",
  "--allow-scripts",
  "--ignore-scripts",
  "--conditions",
  "--require",
  "--import",
  "--exclude-unused-npm",
  "--package-json",
  "--npm",
  "--no-npm",
  // `ende install`/`add --dev` added npm devDependencies. Listed so a typo'd
  // or old `--dev` isn't answered with "a similar argument exists: '--yes'".
  "--dev",
  "--bundle",
  "--minify",
  "--canary",
  "--rc",
  "--release-candidate",
  "--lts",
];

/// The tip for an unknown `flag` (without any `=value`) passed to `command`,
/// if it is a flag Ende removed.
pub(crate) fn removed_flag_tip(
  flag: &str,
  command: &CommandDef,
) -> Option<String> {
  // `-t` was only `ende serve`'s short alias for `--tunnel`.
  let removed =
    REMOVED_FLAGS.contains(&flag) || (flag == "-t" && command.name == "serve");
  if !removed {
    return None;
  }
  if flag == "--import" {
    return Some(
      "`--import` is not supported in Ende; use `--preload` instead".into(),
    );
  }
  Some(format!("`{flag}` is not supported in Ende"))
}

/// (Ende only.) `init`'s positional takes everything after the folder, for
/// `--jsr`'s initializer. Without --jsr, what follows the folder is init's
/// own flags: parse them, so `ende init app -h` shows help and
/// `ende init app --bogus` is an error.
fn init_flags_after_dir(parsed: &mut ParseResult) -> Result<(), CliError> {
  if parsed.subcommand.as_deref() != Some("init") || parsed.get_bool("jsr") {
    return Ok(());
  }
  let Some(arg) = parsed.args.iter_mut().find(|a| a.name == "args") else {
    return Ok(());
  };
  if arg.values.len() < 2 {
    return Ok(());
  }
  let rest = arg.values.split_off(1);
  let after = crate::parse::parse(
    &crate::defs::INIT_AFTER_DIR,
    &std::iter::once("init".to_string())
      .chain(rest)
      .collect::<Vec<_>>(),
  )?;
  for found in after.args {
    match parsed.args.iter_mut().find(|a| a.name == found.name) {
      Some(existing) => {
        existing.is_present |= found.is_present;
        existing.count += found.count;
        existing.values.extend(found.values);
      }
      None => parsed.args.push(found),
    }
  }
  parsed.deprecated_shorts.extend(after.deprecated_shorts);
  Ok(())
}

/// (Ende only.) `--lock old.lock` was the old spelling. `--lock` now takes
/// its path only after `=`, so `old.lock` would be read as the script, the
/// package or the task: say how to write it instead. Only the word right
/// after a bare `--lock` counts, and nothing after `--`.
fn lock_path_without_equals(
  parsed: &ParseResult,
  args: &[String],
) -> Result<(), CliError> {
  if !parsed.contains("lock") || parsed.get_one("lock").is_some() {
    return Ok(());
  }
  let before_double_dash = args
    .iter()
    .skip(1)
    .take_while(|arg| arg.as_str() != "--")
    .collect::<Vec<_>>();
  let lockfile = before_double_dash
    .windows(2)
    .find(|pair| pair[0] == "--lock")
    .map(|pair| pair[1])
    .filter(|next| next.ends_with(".lock"));
  match lockfile {
    Some(lockfile) => Err(CliError::new(
      CliErrorKind::InvalidValue,
      format!("`--lock` takes its path after `=`: `--lock={lockfile}`"),
    )),
    None => Ok(()),
  }
}

/// (Ende only.) Whether `ende <word>` names a command rather than a script.
/// A script has an extension, a slash (or `\` on Windows) or a URL scheme;
/// `-` is stdin.
fn is_bare_word(word: &str) -> bool {
  let names_a_script = word.is_empty()
    || word == "-"
    || word.contains(['.', '/', ':'])
    || (cfg!(windows) && word.contains('\\'));
  !names_a_script
}

/// When no subcommand is provided: if there is a script arg, treat as
/// bare `run`; otherwise enter REPL.
fn default_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  // Check if there's a script_arg (from default subcommand = run)
  let script = result.get_one("script_arg");
  if let Some(script) = script {
    if REMOVED_SUBCOMMANDS.contains(&script) {
      return Err(
        CliError::new(
          CliErrorKind::UnknownSubcommand,
          // (Ende only.) "unknown command", as for any other word.
          format!("unknown command '{script}'"),
        )
        .with_suggestion(format!("`ende {script}` is not supported in Ende")),
      );
    }
    // Check if the script name is actually a known subcommand name.
    // If so, a non-global flag was placed before it and we should error.
    // (Ende only.) The parser's own list of subcommands, so one added later
    // (`grants`, `list`, `link`, `ci`, `desktop`...) is never missed here.
    let is_known_subcommand =
      crate::defs::ENDE_ROOT.find_subcommand(script).is_some();
    if is_known_subcommand {
      // Check if any non-global flags were parsed before this
      // subcommand name. If so, the user likely put flags before
      // the subcommand.
      let has_non_global_flags = result.args.iter().any(|a| {
        a.is_present
          && a.name != "script_arg"
          && a.name != "log-level"
          && a.name != "quiet"
          && a.name != "no-color"
          && a.name != "http-timeout"
          && a.name != "unstable"
      });
      if has_non_global_flags {
        // Find which flags were set
        let flag_names: Vec<String> = result
          .args
          .iter()
          .filter(|a| {
            a.is_present
              && a.name != "script_arg"
              && a.name != "log-level"
              && a.name != "quiet"
              && a.name != "no-color"
              && a.name != "http-timeout"
              && a.name != "unstable"
          })
          .filter_map(|a| {
            // Try to find the long flag name
            let root = &crate::defs::ENDE_ROOT;
            let cmd = root.find_subcommand("run").unwrap_or(root);
            cmd
              .all_args()
              .find(|ad| ad.name == a.name)
              .and_then(|ad| ad.long)
              .map(|l| format!("--{l}"))
          })
          .collect();
        let first_flag = flag_names
          .first()
          .cloned()
          .unwrap_or_else(|| "unknown".to_string());
        let mut err = CliError::new(
          CliErrorKind::UnknownFlag,
          format!("unexpected argument '{first_flag}' found"),
        );
        // Only claim `<subcommand> <flag>` exists when that subcommand
        // actually accepts the flag (see issue #27336).
        let accepts_flag = crate::defs::ENDE_ROOT
          .find_subcommand(script)
          .is_some_and(|sub| {
            sub
              .find_arg_long(first_flag.trim_start_matches('-'))
              .is_some()
          });
        if accepts_flag {
          err = err.with_suggestion(format!("'{script} {first_flag}' exists"));
        }
        return Err(err);
      }
    }

    // (Ende only.) A word with no extension, no slash and no URL scheme is
    // a mistyped command, not a script. `ende ./script` or `ende run script`
    // runs a file with no extension.
    if !is_known_subcommand
      && !result.script_after_double_dash
      && is_bare_word(script)
    {
      let mut err = crate::error::unknown_command(
        script,
        &crate::defs::ENDE_ROOT,
        Some(crate::error::run_a_file_tip(script)),
      );
      err.unknown_command = Some(script.to_string());
      return Err(err);
    }
    // (Ende only.) The same usage error as `ende x npm:...`.
    if script.starts_with("npm:") {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        format!("npm packages are not supported in Ende (found '{script}')."),
      ));
    }

    // Bare run - same as `ende run` but with bare=true
    runtime_args_parse(result, flags, true, true)?;
    ext_arg_parse(result, flags);
    flags.code_cache_enabled = !result.get_bool("no-code-cache");
    let coverage_dir = if result.contains("coverage") {
      Some(result.get_one("coverage").unwrap_or("coverage").to_string())
    } else {
      None
    };
    cpu_prof_parse(result, flags);

    let watch = watch_arg_parse_with_paths(result);
    if script == "-" && watch.is_some() {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        "--watch and --watch-hmr cannot be used while reading from stdin.",
      ));
    }
    flags.watch = watch;
    flags.subcommand = EndeSubcommand::Run(RunFlags {
      script: script.to_string(),
      bare: true,
      coverage_dir,
      print_task_list: false,
    });
  } else {
    // Check if any run-specific flags were provided without a script.
    // If so, the user likely meant to run a script but forgot it.
    let has_v8_help = result
      .get_many("v8-flags")
      .is_some_and(|v| v.iter().any(|f| f == "--help"));

    // Check for flags that indicate run intent (not REPL)
    let has_run_flags = result.get_bool("no-config")
      || result.contains("config")
      || result.contains("import-map")
      || result.contains("no-remote")
      || result.contains("lock")
      || result.contains("no-lock")
      || result.contains("reload")
      || result.contains("frozen-lockfile")
      || result.contains("cert")
      || result.contains("check")
      || result.contains("no-check");

    if has_run_flags && !has_v8_help {
      return Err(CliError::new(
        CliErrorKind::MissingRequired,
        "[SCRIPT_ARG] may only be omitted with --v8-flags=--help, else to use the repl with arguments, please use the `ende repl` subcommand\n\nUsage: ende [OPTIONS] [COMMAND] [SCRIPT_ARG]...",
      ));
    }

    // No script -> REPL with default command
    repl_parse(result, flags, true)?;
  }
  Ok(())
}

// ============================================================
// Global args
// ============================================================

fn global_args_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(level) = result.get_one("log-level") {
    flags.log_level = match level {
      "trace" => Some(log::Level::Trace),
      "debug" => Some(log::Level::Debug),
      "info" => Some(log::Level::Info),
      "warn" => Some(log::Level::Warn),
      "error" => Some(log::Level::Error),
      _ => None,
    };
  }
  if result.get_bool("quiet") {
    flags.log_level = Some(log::Level::Error);
  }
  // (Ende only.)
  if result.get_bool("no-color") {
    flags.no_color = true;
  }
  // (Ende only.)
  if let Some(seconds) = result.get_one("http-timeout") {
    flags.http_timeout = seconds.parse().ok();
  }
}

// ============================================================
// Shared arg group parsers
// ============================================================

fn compile_args_parse(result: &ParseResult, flags: &mut Flags) {
  compile_args_without_check_parse(result, flags);
  no_check_arg_parse(result, flags);
  check_arg_parse(result, flags);
}

fn compile_args_without_check_parse(result: &ParseResult, flags: &mut Flags) {
  import_map_arg_parse(result, flags);
  no_remote_arg_parse(result, flags);
  vendor_dir_arg_parse(result, flags);
  config_args_parse(result, flags);
  reload_arg_parse(result, flags);
  lock_args_parse(result, flags);
  ca_file_arg_parse(result, flags);
  unsafely_ignore_certificate_errors_parse(result, flags);
  min_dep_age_arg_parse(result, flags);
}

fn runtime_args_parse(
  result: &ParseResult,
  flags: &mut Flags,
  include_perms: bool,
  include_inspector: bool,
) -> Result<(), CliError> {
  compile_args_parse(result, flags);
  cached_only_arg_parse(result, flags);
  if include_perms {
    permission_args_parse(result, flags)?;
  }
  if include_inspector {
    inspect_arg_parse(result, flags)?;
  }
  location_arg_parse(result, flags);
  v8_flags_arg_parse(result, flags);
  seed_arg_parse(result, flags);
  enable_testing_features_arg_parse(result, flags);
  env_file_arg_parse(result, flags);
  trace_ops_parse(result, flags);
  eszip_arg_parse(result, flags);
  preload_arg_parse(result, flags);
  Ok(())
}

/// Expand bare port entries (e.g. ":8080") into full host:port entries
/// for 0.0.0.0, 127.0.0.1, and localhost.
fn expand_net_list(entries: Vec<String>) -> Vec<String> {
  let mut out = Vec::new();
  for entry in entries {
    if let Some(port_str) = entry.strip_prefix(':')
      && port_str.parse::<u16>().is_ok()
    {
      for host in &["0.0.0.0", "127.0.0.1", "localhost"] {
        out.push(format!("{}:{}", host, port_str));
      }
      continue;
    }
    out.push(entry);
  }
  out
}

fn permission_args_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  if result.contains("permission-set") {
    flags.permission_set =
      Some(result.get_one("permission-set").unwrap_or("").to_string());
  }

  // Helper: for permission flags that use Append + ZeroOrMore + value_delimiter
  // get_many returns Some(&[]) when flag is present without value,
  // Some(&[values...]) when flag has values, None when absent.
  macro_rules! perm_flag {
    ($name:expr, $field:expr) => {
      if let Some(values) = result.get_many($name) {
        $field = Some(values.iter().map(|s| s.to_string()).collect());
      }
    };
  }

  // Path lists must retain doubled commas until escape parsing.
  macro_rules! path_perm_flag {
    ($name:expr, $field:expr) => {
      if let Some(values) = result.get_many($name) {
        let mut paths = Vec::new();
        for value in values {
          paths.extend(escape_and_split_commas(value.to_string())?);
        }
        $field = Some(paths);
      }
    };
  }

  path_perm_flag!("allow-read", flags.permissions.allow_read);
  path_perm_flag!("deny-read", flags.permissions.deny_read);
  path_perm_flag!("ignore-read", flags.permissions.ignore_read);
  path_perm_flag!("allow-write", flags.permissions.allow_write);
  path_perm_flag!("deny-write", flags.permissions.deny_write);
  perm_flag!("allow-net", flags.permissions.allow_net);
  perm_flag!("deny-net", flags.permissions.deny_net);

  // Expand bare port entries in net lists
  if let Some(ref mut net) = flags.permissions.allow_net {
    *net = expand_net_list(std::mem::take(net));
  }
  if let Some(ref mut net) = flags.permissions.deny_net {
    *net = expand_net_list(std::mem::take(net));
  }
  perm_flag!("allow-env", flags.permissions.allow_env);
  perm_flag!("deny-env", flags.permissions.deny_env);
  perm_flag!("ignore-env", flags.permissions.ignore_env);
  perm_flag!("allow-run", flags.permissions.allow_run);
  perm_flag!("deny-run", flags.permissions.deny_run);
  perm_flag!("allow-sys", flags.permissions.allow_sys);
  perm_flag!("deny-sys", flags.permissions.deny_sys);
  path_perm_flag!("allow-ffi", flags.permissions.allow_ffi);
  path_perm_flag!("deny-ffi", flags.permissions.deny_ffi);
  perm_flag!("allow-import", flags.permissions.allow_import);
  perm_flag!("deny-import", flags.permissions.deny_import);

  if result.get_bool("allow-all") {
    flags.permissions.allow_all = true;
  }

  if result.get_bool("no-prompt") {
    flags.permissions.no_prompt = true;
  }

  if result.get_bool("allow-hrtime") || result.get_bool("deny-hrtime") {
    // use eprintln instead of log::warn because logging hasn't been initialized yet
    #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
    {
      eprintln!(
        "{} `allow-hrtime` and `deny-hrtime` have been removed, as high resolution time is now always allowed",
        ende_runtime::colors::yellow("Warning")
      );
    }
  }
  Ok(())
}

fn inspect_arg_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  const DEFAULT: &str = "127.0.0.1:9229";
  if result.contains("inspect") {
    flags.inspect = Some(parse_socket_addr(
      result.get_one("inspect").unwrap_or(DEFAULT),
    )?);
  }
  if result.contains("inspect-brk") {
    flags.inspect_brk = Some(parse_socket_addr(
      result.get_one("inspect-brk").unwrap_or(DEFAULT),
    )?);
  }
  if result.contains("inspect-wait") {
    flags.inspect_wait = Some(parse_socket_addr(
      result.get_one("inspect-wait").unwrap_or(DEFAULT),
    )?);
  }
  if let Some(uid_str) = result.get_one("inspect-publish-uid") {
    let mut uid = InspectPublishUid {
      console: false,
      http: false,
    };
    for part in uid_str.split(',') {
      match part.trim() {
        "stderr" | "console" => uid.console = true,
        "http" => uid.http = true,
        _ => {}
      }
    }
    flags.inspect_publish_uid = Some(uid);
  }
  Ok(())
}

fn config_args_parse(result: &ParseResult, flags: &mut Flags) {
  flags.config_flag = if result.get_bool("no-config") {
    ConfigFlag::Disabled
  } else if let Some(config) = result.get_one("config") {
    ConfigFlag::Path(config.to_string())
  } else {
    ConfigFlag::Discover
  };
}

fn import_map_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(path) = result.get_one("import-map") {
    flags.import_map_path = Some(path.to_string());
  }
}

fn no_remote_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.get_bool("no-remote") {
    flags.no_remote = true;
  }
}

fn vendor_dir_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.contains("vendor") {
    let value = result.get_one("vendor");
    flags.vendor = Some(!matches!(value, Some("false")));
  }
}

fn reload_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(values) = result.get_many("reload") {
    if values.is_empty() {
      flags.reload = true;
    } else {
      flags.cache_blocklist = values.iter().map(|s| s.to_string()).collect();
      flags.reload = false;
    }
  }
}

fn lock_args_parse(result: &ParseResult, flags: &mut Flags) {
  if result.contains("lock") {
    flags.lock =
      Some(result.get_one("lock").unwrap_or("ende.lock").to_string());
  }
  if result.get_bool("no-lock") {
    flags.no_lock = true;
  }
  frozen_lockfile_arg_parse(result, flags);
}

fn frozen_lockfile_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.contains("frozen-lockfile") {
    let value = result.get_one("frozen-lockfile");
    flags.frozen_lockfile = Some(match value {
      Some("false") => false,
      _ => true, // --frozen-lockfile without value or with any other value
    });
  }
}

fn ca_file_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(cert) = result.get_one("cert") {
    if let Some(b64) = cert.strip_prefix("base64:") {
      if let Some(bytes) = base64_decode(b64) {
        flags.ca_data = Some(CaData::Bytes(bytes));
      } else {
        flags.ca_data = Some(CaData::File(cert.to_string()));
      }
    } else {
      flags.ca_data = Some(CaData::File(cert.to_string()));
    }
  }
}

/// Simple base64 decoder (standard alphabet, with optional padding).
fn base64_decode(input: &str) -> Option<Vec<u8>> {
  const TABLE: [u8; 128] = {
    let mut t = [255u8; 128];
    let mut i = 0u8;
    while i < 26 {
      t[(b'A' + i) as usize] = i;
      t[(b'a' + i) as usize] = i + 26;
      i += 1;
    }
    let mut i = 0u8;
    while i < 10 {
      t[(b'0' + i) as usize] = i + 52;
      i += 1;
    }
    t[b'+' as usize] = 62;
    t[b'/' as usize] = 63;
    t
  };

  let input = input.trim_end_matches('=');
  let mut out = Vec::with_capacity(input.len() * 3 / 4);
  let mut buf: u32 = 0;
  let mut bits: u32 = 0;

  for &b in input.as_bytes() {
    if b >= 128 {
      return None;
    }
    let val = TABLE[b as usize];
    if val == 255 {
      return None;
    }
    buf = (buf << 6) | val as u32;
    bits += 6;
    if bits >= 8 {
      bits -= 8;
      out.push((buf >> bits) as u8);
      buf &= (1 << bits) - 1;
    }
  }

  Some(out)
}

fn unsafely_ignore_certificate_errors_parse(
  result: &ParseResult,
  flags: &mut Flags,
) {
  if let Some(values) = result.get_many("unsafely-ignore-certificate-errors") {
    flags.unsafely_ignore_certificate_errors =
      Some(values.iter().map(|s| s.to_string()).collect());
  }
}

fn min_dep_age_arg_parse(result: &ParseResult, flags: &mut Flags) {
  // The parser has already rejected a value that doesn't parse (its
  // `value_parser`), so `.ok()` drops nothing the user typed.
  if let Some(age) = result.get_one("min-dep-age") {
    flags.minimum_dependency_age = ende_config::parse_minutes_duration_or_date(
      &sys_traits::impls::RealSys,
      age,
    )
    .ok();
  }
}

fn cached_only_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.get_bool("cached-only") {
    flags.cached_only = true;
  }
}

fn location_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(loc) = result.get_one("location") {
    flags.location = ende_core::url::Url::parse(loc).ok().map(|mut url| {
      // Mirror clap's location value_parser, which strips any credentials.
      let _ = url.set_username("");
      let _ = url.set_password(None);
      url
    });
  }
}

fn v8_flags_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(values) = result.get_many("v8-flags") {
    flags.v8_flags = values.iter().map(|s| s.to_string()).collect();
  }
}

fn seed_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(seed_str) = result.get_one("seed")
    && let Ok(seed) = seed_str.parse::<u64>()
  {
    flags.seed = Some(seed);
    flags.v8_flags.push(format!("--random-seed={seed}"));
  }
}

fn enable_testing_features_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.get_bool("enable-testing-features") {
    flags.enable_testing_features = true;
  }
}

fn env_file_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.contains("env-file") {
    // Get the parsed arg directly to check count vs values
    let parsed_arg = result.args.iter().find(|a| a.name == "env-file");
    if let Some(pa) = parsed_arg {
      let mut files = Vec::new();
      // Each occurrence where count > values.len() was a bare --env-file
      // (no value), which defaults to ".env"
      let bare_count = pa.count.saturating_sub(pa.values.len());
      for _ in 0..bare_count {
        files.push(".env".to_string());
      }
      files.extend(pa.values.iter().cloned());
      if files.is_empty() {
        files.push(".env".to_string());
      }
      // (Ende only.) A bare flag's `.env` may be missing; see `Flags`.
      flags.env_file_default = files.len() > pa.values.len();
      flags.env_file = Some(files);
    } else {
      flags.env_file = Some(vec![".env".to_string()]);
      flags.env_file_default = true;
    }
  }
}

fn trace_ops_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(values) = result.get_many("trace-ops") {
    flags.trace_ops = Some(values.iter().map(|s| s.to_string()).collect());
  }
}

fn eszip_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.get_bool("eszip-internal-do-not-use") {
    flags.eszip = true;
  }
}

fn preload_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(values) = result.get_many("preload") {
    flags.preload = values.iter().map(|s| s.to_string()).collect();
  }
}

fn ext_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(ext) = result.get_one("ext") {
    flags.ext = Some(ext.to_string());
  }
}

fn unstable_args_parse(result: &ParseResult, flags: &mut Flags) {
  if result.get_bool("unstable") {
    flags.unstable_config.legacy_flag_enabled = true;
  }

  // Map each unstable feature flag to features list and individual bools
  let unstable_features: &[UnstableFeatureEntry] = &[
    (
      "unstable-lazy-dynamic-imports",
      Some(|c: &mut UnstableConfig| c.lazy_dynamic_imports = true),
    ),
    (
      "unstable-sloppy-imports",
      Some(|c: &mut UnstableConfig| c.sloppy_imports = true),
    ),
    (
      "unstable-raw-imports",
      Some(|c: &mut UnstableConfig| c.raw_imports = true),
    ),
    ("unstable-ffi", None),
    ("unstable-worker-options", None),
    ("unstable-broadcast-channel", None),
    ("unstable-cron", None),
    ("unstable-fs", None),
    ("unstable-http", None),
    ("unstable-lockfile-v5", None),
    ("unstable-net", None),
    ("unstable-no-legacy-abort", None),
    ("unstable-otel", None),
    ("unstable-process", None),
    ("unstable-subdomain-wildcards", None),
    ("unstable-temporal", None),
    ("unstable-tsc7", None),
    ("unstable-unsafe-proto", None),
    ("unstable-vsock", None),
    ("unstable-webgpu", None),
  ];

  for (flag_name, setter) in unstable_features {
    if result.get_bool(flag_name) {
      // Extract feature name (strip "unstable-" prefix)
      let feature = flag_name.strip_prefix("unstable-").unwrap_or(flag_name);
      flags.unstable_config.features.push(feature.to_string());
      if let Some(setter) = setter {
        setter(&mut flags.unstable_config);
      }
    }
  }

  // Sort features for deterministic output
  flags.unstable_config.features.sort();
}

fn no_check_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.contains("no-check") {
    if let Some(value) = result.get_one("no-check") {
      match value {
        "remote" => flags.type_check_mode = TypeCheckMode::Local,
        _ => {
          // The parser rejects any other value.
        }
      }
    } else {
      flags.type_check_mode = TypeCheckMode::None;
    }
  }
}

fn check_arg_parse(result: &ParseResult, flags: &mut Flags) {
  if result.contains("check") {
    if let Some(value) = result.get_one("check") {
      match value {
        "all" => flags.type_check_mode = TypeCheckMode::All,
        _ => {
          // The parser rejects any other value.
        }
      }
    } else {
      flags.type_check_mode = TypeCheckMode::Local;
    }
  }
}

fn cpu_prof_parse(result: &ParseResult, flags: &mut Flags) {
  let enabled = result.get_bool("cpu-prof");
  let dir = result.get_one("cpu-prof-dir").map(|s| s.to_string());
  let name = result.get_one("cpu-prof-name").map(|s| s.to_string());
  let interval = result
    .get_one("cpu-prof-interval")
    .and_then(|s| s.parse::<u32>().ok());
  // md and flamegraph flags do not exist in our defs currently,
  // but handle them gracefully
  let md = result.get_bool("cpu-prof-md");
  let flamegraph = result.get_bool("cpu-prof-flamegraph");

  if enabled
    || dir.is_some()
    || name.is_some()
    || interval.is_some()
    || md
    || flamegraph
  {
    flags.cpu_prof = Some(CpuProfFlags {
      dir,
      name,
      interval,
      md,
      flamegraph,
    });
  }
}

fn allow_and_deny_import_parse(result: &ParseResult, flags: &mut Flags) {
  if let Some(values) = result.get_many("allow-import") {
    flags.permissions.allow_import =
      Some(values.iter().map(|s| s.to_string()).collect());
  }
  if let Some(values) = result.get_many("deny-import") {
    flags.permissions.deny_import =
      Some(values.iter().map(|s| s.to_string()).collect());
  }
}

// ============================================================
// Watch helpers
// ============================================================

/// Parse watch flags without paths (for check, compile).
fn watch_arg_parse(result: &ParseResult) -> Option<WatchFlagsWithPaths> {
  if result.contains("watch") {
    Some(WatchFlagsWithPaths {
      hmr: false,
      paths: vec![],
      no_clear_screen: result.get_bool("no-clear-screen"),
      exclude: result
        .get_many("watch-exclude")
        .map(|v| v.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default(),
    })
  } else {
    None
  }
}

/// Parse watch flags with paths (for run, serve, test).
fn watch_arg_parse_with_paths(
  result: &ParseResult,
) -> Option<WatchFlagsWithPaths> {
  if result.contains("watch") {
    let paths = result
      .get_many("watch")
      .map(|v| v.iter().map(|s| s.to_string()).collect())
      .unwrap_or_default();
    return Some(WatchFlagsWithPaths {
      paths,
      hmr: false,
      no_clear_screen: result.get_bool("no-clear-screen"),
      exclude: result
        .get_many("watch-exclude")
        .map(|v| v.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default(),
    });
  }

  if result.contains("hmr") {
    let paths = result
      .get_many("hmr")
      .map(|v| v.iter().map(|s| s.to_string()).collect())
      .unwrap_or_default();
    return Some(WatchFlagsWithPaths {
      paths,
      hmr: true,
      no_clear_screen: result.get_bool("no-clear-screen"),
      exclude: result
        .get_many("watch-exclude")
        .map(|v| v.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default(),
    });
  }

  None
}

// ============================================================
// Subcommand conversion functions
// ============================================================

fn validate_permission_args(
  _result: &ParseResult,
  flags: &Flags,
) -> Result<(), CliError> {
  // Validate env var names: reject names containing '=' or '\0'
  if let Some(ref envs) = flags.permissions.allow_env {
    for name in envs {
      if name.contains('=') || name.contains('\0') {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!("invalid env var name: '{name}'"),
        ));
      }
    }
  }
  if let Some(ref envs) = flags.permissions.deny_env {
    for name in envs {
      if name.contains('=') || name.contains('\0') {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!("invalid env var name: '{name}'"),
        ));
      }
    }
  }

  // Validate sys descriptor names
  if let Some(ref sys) = flags.permissions.allow_sys {
    for name in sys {
      if !name.is_empty() && SysDescriptor::parse(name.to_string()).is_err() {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!("unknown sys descriptor: '{name}'"),
        ));
      }
    }
  }
  if let Some(ref sys) = flags.permissions.deny_sys {
    for name in sys {
      if !name.is_empty() && SysDescriptor::parse(name.to_string()).is_err() {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!("unknown sys descriptor: '{name}'"),
        ));
      }
    }
  }

  // Validate reload values are valid URLs or specifier prefixes (npm:, jsr:)
  for url in &flags.cache_blocklist {
    if url.is_empty() || url.starts_with("./") || url.starts_with('/') {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        format!("invalid reload URL: '{url}'"),
      ));
    }
    // Must contain "://" (http://, https://, file://) or be a known
    // specifier prefix (npm:, jsr:)
    if !url.contains("://")
      && !url.starts_with("npm:")
      && !url.starts_with("jsr:")
    {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        format!("invalid reload URL: '{url}'"),
      ));
    }
  }

  // Validate net/import flags don't contain URLs (must be domains/IPs only)
  fn check_no_url_scheme(
    values: &Option<Vec<String>>,
    _flag_name: &str,
  ) -> Result<(), CliError> {
    if let Some(vals) = values {
      for val in vals {
        if val.contains("://") {
          return Err(CliError::new(
            CliErrorKind::InvalidValue,
            format!(
              "invalid value '{val}': URLs are not supported, only domains and IPs"
            ),
          ));
        }
      }
    }
    Ok(())
  }
  check_no_url_scheme(&flags.permissions.allow_net, "--allow-net")?;
  check_no_url_scheme(&flags.permissions.deny_net, "--deny-net")?;
  check_no_url_scheme(&flags.permissions.allow_import, "--allow-import")?;
  check_no_url_scheme(&flags.permissions.deny_import, "--deny-import")?;
  check_no_url_scheme(
    &flags.unsafely_ignore_certificate_errors,
    "--unsafely-ignore-certificate-errors",
  )?;

  // Validate --allow-all conflicts with specific allow flags
  if flags.permissions.allow_all {
    let conflicting_flags: &[(&str, &Option<Vec<String>>)] = &[
      ("--allow-read", &flags.permissions.allow_read),
      ("--allow-write", &flags.permissions.allow_write),
      ("--allow-net", &flags.permissions.allow_net),
      ("--allow-env", &flags.permissions.allow_env),
      ("--allow-run", &flags.permissions.allow_run),
      ("--allow-sys", &flags.permissions.allow_sys),
      ("--allow-ffi", &flags.permissions.allow_ffi),
      ("--allow-import", &flags.permissions.allow_import),
    ];

    // Only check if this is not the REPL default (where allow_all is auto-set)
    if !matches!(
      flags.subcommand,
      EndeSubcommand::Repl(ReplFlags {
        is_default_command: true,
        ..
      })
    ) {
      for (flag_name, value) in conflicting_flags {
        if value.is_some() {
          return Err(CliError::new(
            CliErrorKind::InvalidValue,
            format!("--allow-all conflicts with {flag_name}"),
          ));
        }
      }
    }
  }

  Ok(())
}

/// Split a comma-separated value string, where `,,` is an escaped literal comma.
/// Returns an error if any empty values are produced.
pub fn escape_and_split_commas(s: String) -> Result<Vec<String>, CliError> {
  let mut result = vec![];
  let mut current = String::new();
  let mut chars = s.chars();

  while let Some(c) = chars.next() {
    if c == ',' {
      if let Some(next) = chars.next() {
        if next == ',' {
          current.push(',');
        } else {
          if current.is_empty() {
            return Err(CliError::new(
              CliErrorKind::InvalidValue,
              "Empty values are not allowed",
            ));
          }

          result.push(current.clone());
          current.clear();
          current.push(next);
        }
      } else {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          "Empty values are not allowed",
        ));
      }
    } else {
      current.push(c);
    }
  }

  if current.is_empty() {
    return Err(CliError::new(
      CliErrorKind::InvalidValue,
      "Empty values are not allowed",
    ));
  }

  result.push(current);

  Ok(result)
}

fn run_parse(
  result: &ParseResult,
  flags: &mut Flags,
  force_hmr: bool,
) -> Result<(), CliError> {
  runtime_args_parse(result, flags, true, true)?;
  ext_arg_parse(result, flags);

  flags.code_cache_enabled = !result.get_bool("no-code-cache");
  let coverage_dir = if result.contains("coverage") {
    Some(result.get_one("coverage").unwrap_or("coverage").to_string())
  } else {
    None
  };
  cpu_prof_parse(result, flags);

  if let Some(script) = result.get_one("script_arg") {
    let mut watch = watch_arg_parse_with_paths(result);
    // `ende watch` is an alias for `ende run --watch-hmr`, so enable hot
    // module replacement watching by default when no explicit watch flag
    // was passed.
    if force_hmr {
      match &mut watch {
        Some(watch) => watch.hmr = true,
        None => {
          watch = Some(WatchFlagsWithPaths {
            hmr: true,
            paths: vec![],
            no_clear_screen: result.get_bool("no-clear-screen"),
            exclude: result
              .get_many("watch-exclude")
              .map(|v| v.iter().map(|s| s.to_string()).collect())
              .unwrap_or_default(),
          });
        }
      }
    }
    if script == "-" && watch.is_some() {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        "--watch and --watch-hmr cannot be used while reading from stdin.",
      ));
    }
    flags.watch = watch;
    flags.subcommand = EndeSubcommand::Run(RunFlags {
      script: script.to_string(),
      bare: false,
      coverage_dir,
      print_task_list: false,
    });
  } else if !flags.v8_flags.is_empty() {
    // `ende run --v8-flags=--help` with no script
    flags.subcommand = EndeSubcommand::Run(RunFlags {
      script: "_".to_string(),
      bare: false,
      coverage_dir: None,
      print_task_list: false,
    });
  } else if force_hmr {
    // (Ende only.) `ende watch` has no task list to show.
    let watch = &crate::defs::WATCH_SUBCOMMAND;
    return Err(CliError::new(
      CliErrorKind::MissingRequired,
      crate::parse::missing_argument_message(watch, "a script to run"),
    ));
  } else {
    // `ende run` with no script - show available tasks
    flags.subcommand = EndeSubcommand::Run(RunFlags {
      script: String::new(),
      bare: false,
      coverage_dir: None,
      print_task_list: true,
    });
  }
  Ok(())
}

fn serve_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  let port = result
    .get_one("port")
    .and_then(|s| s.parse::<u16>().ok())
    .unwrap_or(8000);
  let host = result
    .get_one("host")
    .map(|s| s.to_string())
    .unwrap_or_else(|| "0.0.0.0".to_string());

  runtime_args_parse(result, flags, true, true)?;
  flags.code_cache_enabled = !result.get_bool("no-code-cache");

  let script = result
    .get_one("script_arg")
    .map(|s| s.to_string())
    .unwrap_or_default();

  ext_arg_parse(result, flags);
  cpu_prof_parse(result, flags);

  let parallel = result.get_bool("parallel");

  flags.watch = watch_arg_parse_with_paths(result);
  flags.subcommand = EndeSubcommand::Serve(ServeFlags {
    script,
    port,
    host,
    parallel,
    open_site: result.get_bool("open"),
  });
  Ok(())
}

fn eval_parse(result: &ParseResult, flags: &mut Flags) -> Result<(), CliError> {
  // eval accepts the permission flags, so parse them: its deny flags must
  // apply even though it allows everything else. Upstream Deno skips them
  // here and silently ignores `--deny-*`; Ende diverges on purpose.
  runtime_args_parse(result, flags, true, true)?;
  // eval implies allow all permissions, so its allow flags change nothing:
  // drop them rather than let them conflict with --allow-all.
  let permissions = &mut flags.permissions;
  permissions.allow_all = true;
  permissions.allow_read = None;
  permissions.allow_write = None;
  permissions.allow_net = None;
  permissions.allow_env = None;
  permissions.allow_run = None;
  permissions.allow_sys = None;
  permissions.allow_ffi = None;
  permissions.allow_import = None;

  ext_arg_parse(result, flags);
  cpu_prof_parse(result, flags);

  let print = result.get_bool("print");
  // (Ende only.) No code is a usage error, not an empty program: the parser
  // requires `code_arg` (see `missing_argument` in parse.rs).
  let code = result.get_one("code_arg").unwrap_or_default().to_string();

  flags.subcommand = EndeSubcommand::Eval(EvalFlags { print, code });
  Ok(())
}

fn fmt_parse(result: &ParseResult, flags: &mut Flags) {
  config_args_parse(result, flags);
  ext_arg_parse(result, flags);

  let include = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let ignore = result
    .get_many("ignore")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  let use_tabs = if result.contains("use-tabs") {
    Some(!matches!(result.get_one("use-tabs"), Some("false")))
  } else {
    None
  };

  let line_width = result
    .get_one("line-width")
    .and_then(|s| s.parse::<u32>().ok())
    .and_then(NonZeroU32::new);
  let indent_width = result
    .get_one("indent-width")
    .and_then(|s| s.parse::<u8>().ok())
    .and_then(NonZeroU8::new);

  let single_quote = if result.contains("single-quote") {
    Some(!matches!(result.get_one("single-quote"), Some("false")))
  } else {
    None
  };

  let prose_wrap = result.get_one("prose-wrap").map(|s| s.to_string());

  let no_semicolons = if result.contains("no-semicolons") {
    Some(!matches!(result.get_one("no-semicolons"), Some("false")))
  } else {
    None
  };

  let unstable_component = result.get_bool("unstable-component");
  let unstable_sql = result.get_bool("unstable-sql");

  flags.watch = watch_arg_parse_with_paths(result);
  flags.subcommand = EndeSubcommand::Fmt(FmtFlags {
    check: result.get_bool("check"),
    fail_fast: result.get_bool("fail-fast"),
    files: FileFlags { include, ignore },
    permit_no_files: result.get_bool("permit-no-files"),
    use_tabs,
    line_width,
    indent_width,
    single_quote,
    prose_wrap,
    no_semicolons,
    no_editorconfig: result.get_bool("no-editorconfig"),
    unstable_component,
    unstable_sql,
  });
}

fn lint_parse(result: &ParseResult, flags: &mut Flags) {
  config_args_parse(result, flags);
  ext_arg_parse(result, flags);
  allow_and_deny_import_parse(result, flags);

  let files = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let ignore = result
    .get_many("ignore")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  let fix = result.get_bool("fix");
  let rules = result.get_bool("rules");
  let maybe_rules_tags = result
    .get_many("rules-tags")
    .map(|v| v.iter().map(|s| s.to_string()).collect());
  let maybe_rules_include = result
    .get_many("rules-include")
    .map(|v| v.iter().map(|s| s.to_string()).collect());
  let maybe_rules_exclude = result
    .get_many("rules-exclude")
    .map(|v| v.iter().map(|s| s.to_string()).collect());
  let json = result.get_bool("json");
  let compact = result.get_bool("compact");

  flags.watch = watch_arg_parse_with_paths(result);
  flags.subcommand = EndeSubcommand::Lint(LintFlags {
    files: FileFlags {
      include: files,
      ignore,
    },
    fix,
    rules,
    maybe_rules_tags,
    maybe_rules_include,
    maybe_rules_exclude,
    permit_no_files: result.get_bool("permit-no-files"),
    json,
    compact,
  });
}

fn test_parse(result: &ParseResult, flags: &mut Flags) -> Result<(), CliError> {
  flags.type_check_mode = TypeCheckMode::Local;
  runtime_args_parse(result, flags, true, true)?;
  ext_arg_parse(result, flags);

  // ende test always uses --no-prompt
  flags.permissions.no_prompt = true;

  let ignore = result
    .get_many("ignore")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  let no_run = result.get_bool("no-run");
  let trace_leaks = result.get_bool("trace-leaks");
  let doc = result.get_bool("doc");
  let filter = result.get_one("filter").map(|s| s.to_string());
  let clean = result.get_bool("clean");

  let fail_fast = if result.contains("fail-fast") {
    let val = result
      .get_one("fail-fast")
      .and_then(|s| s.parse::<usize>().ok())
      .unwrap_or(1);
    match NonZeroUsize::new(val) {
      Some(n) => Some(n),
      None => {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          "the value of --fail-fast must be greater than 0",
        ));
      }
    }
  } else {
    None
  };

  let shard = match result.get_one("shard") {
    Some(s) => match parse_shard(s) {
      Some((index, count)) if index >= 1 && count >= 1 && index <= count => {
        Some((index, count))
      }
      _ => {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!(
            "invalid value '{s}' for '--shard': expected INDEX/COUNT with 1 <= INDEX <= COUNT"
          ),
        ));
      }
    },
    None => None,
  };

  let shuffle = if result.contains("shuffle") {
    let val = result
      .get_one("shuffle")
      .and_then(|s| s.parse::<u64>().ok())
      .unwrap_or(0);
    Some(val)
  } else {
    None
  };

  let include: Vec<String> = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  // (Ende only.) A test module has to be a file: reports, filters, coverage
  // and --watch all name tests by their file. It used to fail as an import
  // of a file named `-`.
  if include.iter().any(|file| file == "-") {
    return Err(CliError::new(
      CliErrorKind::InvalidValue,
      "ende test can't read tests from stdin ('-'). Save them to a file, such as main_test.ts, and pass its path.",
    ));
  }

  let junit_path = result.get_one("junit-path").map(|s| s.to_string());

  let reporter = if let Some(reporter_str) = result.get_one("reporter") {
    match reporter_str {
      "pretty" => TestReporterConfig::Pretty,
      "junit" => TestReporterConfig::Junit,
      "dot" => TestReporterConfig::Dot,
      "tap" => TestReporterConfig::Tap,
      "json" => TestReporterConfig::Json,
      _ => TestReporterConfig::Pretty,
    }
  } else if result.get_bool("json") {
    // (Ende only.)
    TestReporterConfig::Json
  } else {
    TestReporterConfig::Pretty
  };

  // (Ende only.) The JSON report is the whole of stdout, one document.
  if reporter == TestReporterConfig::Json {
    if junit_path.as_deref() == Some("-") {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        "--json writes the report to stdout, so --junit-path can't be '-' with it; give it a file path.",
      ));
    }
    if result.contains("watch") {
      return Err(CliError::new(
        CliErrorKind::InvalidValue,
        "--json can't be used with --watch: a report is one document, and --watch would print one per run.",
      ));
    }
  }

  if matches!(reporter, TestReporterConfig::Dot | TestReporterConfig::Tap) {
    flags.log_level = Some(log::Level::Error);
  }

  let hide_stacktraces = result.get_bool("hide-stacktraces");

  let coverage_dir = if result.contains("coverage") {
    Some(result.get_one("coverage").unwrap_or("coverage").to_string())
  } else {
    None
  };

  flags.watch = watch_arg_parse_with_paths(result);
  flags.subcommand = EndeSubcommand::Test(TestFlags {
    no_run,
    doc,
    coverage_dir,
    coverage_raw_data_only: result.get_bool("coverage-raw-data-only"),
    clean,
    fail_fast,
    files: FileFlags { include, ignore },
    filter,
    shuffle,
    permit_no_files: result.get_bool("permit-no-files"),
    parallel: result.get_bool("parallel"),
    trace_leaks,
    sanitize_ops: result.get_bool("sanitize-ops"),
    sanitize_resources: result.get_bool("sanitize-resources"),
    coverage_threshold: result
      .get_one("coverage-threshold")
      .and_then(|s| s.parse().ok()),
    retry: result
      .get_one("retry")
      .and_then(|s| s.parse().ok())
      .unwrap_or(0),
    repeats: result
      .get_one("repeats")
      .and_then(|s| s.parse().ok())
      .unwrap_or(0),
    shard,
    reporter,
    junit_path,
    hide_stacktraces,
    changed: if result.contains("changed") {
      Some(result.get_one("changed").map(|s| s.to_string()))
    } else {
      None
    },
    related: match result.get_many("related") {
      Some(v) => v
        .iter()
        .flat_map(|s| match escape_and_split_commas(s.to_string()) {
          Ok(parts) => parts.into_iter().map(Ok).collect(),
          Err(e) => vec![Err(e)],
        })
        .collect::<Result<_, _>>()?,
      None => vec![],
    },
    update_snapshots: result.get_bool("update-snapshots"),
  });
  Ok(())
}

/// Parse a `--shard` value of the form `index/count` (1-based index).
fn parse_shard(s: &str) -> Option<(usize, usize)> {
  let (index, count) = s.split_once('/')?;
  Some((index.parse().ok()?, count.parse().ok()?))
}

fn upgrade_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  ca_file_arg_parse(result, flags);
  unsafely_ignore_certificate_errors_parse(result, flags);

  let dry_run = result.get_bool("dry-run");
  let force = result.get_bool("force");
  let version = result.get_one("version").map(|s| s.to_string());
  let output = result.get_one("output").map(|s| s.to_string());
  let checksum = result.get_one("checksum").map(|s| s.to_string());

  let positional = result.get_one("version-positional").map(|s| s.to_string());

  // Handle "pr <number>" and "compass" special positional patterns
  let pr_number_positional = result
    .get_one("pr-number-positional")
    .map(|s| s.to_string());

  let (positional_version, pr, branch) = if positional.as_deref() == Some("pr")
  {
    // "ende upgrade pr <number>" - second positional is the PR number
    let pr_str = pr_number_positional
      .as_deref()
      .or_else(|| result.get_one("pr"));
    match pr_str {
      None => {
        return Err(CliError::new(
          CliErrorKind::MissingRequired,
          "missing PR number for 'ende upgrade pr'",
        ));
      }
      Some(s) => (None, Some(parse_pr_number(s)?), None),
    }
  } else if positional.as_deref() == Some("compass") {
    (None, None, Some("compass".to_string()))
  } else {
    let pr_flag = result.get_one("pr").map(parse_pr_number).transpose()?;
    let branch_flag = result.get_one("branch").map(|s| s.to_string());
    if pr_flag.is_some() {
      (None, pr_flag, None)
    } else if branch_flag.is_some() {
      (None, None, branch_flag)
    } else {
      (positional, None, None)
    }
  };

  // The positional version takes precedence over `--version`.
  let version = positional_version.or(version);
  if let Some(version) = &version {
    check_not_release_channel(version)?;
  }

  flags.subcommand = EndeSubcommand::Upgrade(UpgradeFlags {
    dry_run,
    force,
    version,
    output,
    checksum,
    pr,
    branch,
    no_delta: result.get_bool("no-delta"),
  });
  Ok(())
}

/// A pull request number, with or without a leading `#`.
fn parse_pr_number(s: &str) -> Result<u64, CliError> {
  let digits = s.strip_prefix('#').unwrap_or(s);
  digits
    .parse::<u64>()
    .ok()
    .filter(|n| *n > 0 && digits.starts_with(|c: char| c.is_ascii_digit()))
    .ok_or_else(|| {
      CliError::new(
        CliErrorKind::InvalidValue,
        format!("invalid PR number: '{s}'"),
      )
    })
}

/// Ende has a single release channel, so the channel names and commit hashes
/// that `ende upgrade` used to accept are rejected with a clear error.
fn check_not_release_channel(version: &str) -> Result<(), CliError> {
  const CHANNELS: &[&str] = &["stable", "canary", "rc", "lts", "alpha", "beta"];
  let is_channel = CHANNELS.contains(&version.to_lowercase().as_str());
  let is_commit_hash =
    version.len() == 40 && version.chars().all(|c| c.is_ascii_hexdigit());
  if !is_channel && !is_commit_hash {
    return Ok(());
  }
  let unsupported = if is_channel {
    format!("`{version}`")
  } else {
    format!("installing a commit hash (`{version}`)")
  };
  Err(
    CliError::new(
      CliErrorKind::InvalidValue,
      format!(
        "Ende has a single release channel; {unsupported} is not supported"
      ),
    )
    .with_suggestion("run `ende upgrade` to install the latest release"),
  )
}

fn cache_parse(result: &ParseResult, flags: &mut Flags) {
  compile_args_parse(result, flags);
  allow_and_deny_import_parse(result, flags);
  env_file_arg_parse(result, flags);
  ext_arg_parse(result, flags);

  let files = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  flags.subcommand = EndeSubcommand::Cache(CacheFlags { files });
}

fn check_parse(result: &ParseResult, flags: &mut Flags) {
  flags.type_check_mode = TypeCheckMode::Local;
  compile_args_without_check_parse(result, flags);
  v8_flags_arg_parse(result, flags);

  let files = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_else(|| vec![".".to_string()]);

  if result.get_bool("all") || result.get_bool("remote") {
    flags.type_check_mode = TypeCheckMode::All;
  }
  if result.get_bool("desktop") {
    flags.internal.is_desktop = true;
  }

  flags.watch = watch_arg_parse(result);
  flags.subcommand = EndeSubcommand::Check(CheckFlags {
    files,
    doc: result.get_bool("doc"),
    doc_only: result.get_bool("doc-only"),
    check_js: result.get_bool("check-js"),
    json: result.get_bool("json"),
  });
  flags.code_cache_enabled = !result.get_bool("no-code-cache");
  allow_and_deny_import_parse(result, flags);
}

fn info_parse(result: &ParseResult, flags: &mut Flags) {
  reload_arg_parse(result, flags);
  min_dep_age_arg_parse(result, flags);
  config_args_parse(result, flags);
  import_map_arg_parse(result, flags);
  location_arg_parse(result, flags);
  ca_file_arg_parse(result, flags);
  unsafely_ignore_certificate_errors_parse(result, flags);
  vendor_dir_arg_parse(result, flags);
  lock_args_parse(result, flags);
  no_remote_arg_parse(result, flags);
  allow_and_deny_import_parse(result, flags);

  let json = result.get_bool("json");
  flags.subcommand = EndeSubcommand::Info(InfoFlags {
    file: result.get_one("file").map(|s| s.to_string()),
    json,
  });
}

fn doc_parse(result: &ParseResult, flags: &mut Flags) -> Result<(), CliError> {
  compile_args_without_check_parse(result, flags);
  allow_and_deny_import_parse(result, flags);

  let has_builtin = result.get_bool("builtin");

  // clap marks `source_file` as `required_if_eq_any(html|lint)`: when either
  // `--html` or `--lint` is set, at least one source file (or `--builtin`)
  // must be provided.
  let has_source_file = result
    .get_many("source_file")
    .map(|v| !v.is_empty())
    .unwrap_or(false)
    || has_builtin;
  if (result.get_bool("html") || result.get_bool("lint")) && !has_source_file {
    return Err(CliError::new(
      CliErrorKind::MissingRequired,
      "the following required arguments were not provided:\n  [source_file]...",
    ));
  }
  let source_files = if let Some(values) = result.get_many("source_file") {
    let paths: Vec<String> = values
      .iter()
      .filter(|v| v.as_str() != "--builtin")
      .map(|s| s.to_string())
      .collect();
    if paths.is_empty() {
      DocSourceFileFlag::Builtin
    } else {
      DocSourceFileFlag::Paths(paths)
    }
  } else {
    DocSourceFileFlag::Builtin
  };

  let private = result.get_bool("private");
  let lint = result.get_bool("lint");
  let json = result.get_bool("json");
  let filter = result.get_one("filter").map(|s| s.to_string());

  let html = if result.get_bool("html") {
    let name = result.get_one("name").map(|s| s.to_string());
    let category_docs_path =
      result.get_one("category-docs").map(|s| s.to_string());
    let symbol_redirect_map_path =
      result.get_one("symbol-redirect-map").map(|s| s.to_string());
    let default_symbol_map_path =
      result.get_one("default-symbol-map").map(|s| s.to_string());
    let strip_trailing_html = result.get_bool("strip-trailing-html");
    let output = result
      .get_one("output")
      .map(|s| s.to_string())
      .unwrap_or_else(|| "./docs/".to_string());
    Some(DocHtmlFlag {
      name,
      category_docs_path,
      symbol_redirect_map_path,
      default_symbol_map_path,
      strip_trailing_html,
      output,
    })
  } else {
    None
  };

  flags.subcommand = EndeSubcommand::Doc(DocFlags {
    source_files,
    json,
    lint,
    html,
    filter,
    private,
  });
  Ok(())
}

fn task_parse(result: &ParseResult, flags: &mut Flags) -> Result<(), CliError> {
  config_args_parse(result, flags);
  lock_args_parse(result, flags);
  env_file_arg_parse(result, flags);

  let mut recursive = result.get_bool("recursive");
  let members = result.get_bool("members");
  let filter =
    if let Some(filter) = result.get_one("filter").map(|s| s.to_string()) {
      recursive = false;
      Some(filter)
    } else if recursive || members {
      Some("*".to_string())
    } else {
      None
    };

  let task_name = result.get_one("task_name").map(|s| s.to_string());
  let eval = result.get_bool("eval");

  if eval && task_name.is_none() {
    return Err(CliError::new(
      CliErrorKind::MissingRequired,
      "[TASK] must be specified when using --eval",
    ));
  }

  let concurrency = match result.get_one("jobs") {
    Some(s) => Some(s.parse::<NonZeroUsize>().map_err(|_| {
      CliError::new(
        CliErrorKind::InvalidValue,
        format!("invalid value '{s}' for '--jobs <jobs>'"),
      )
    })?),
    None => None,
  };

  flags.subcommand = EndeSubcommand::Task(TaskFlags {
    cwd: result.get_one("cwd").map(|s| s.to_string()),
    task: task_name,
    is_run: false,
    recursive,
    members,
    filter,
    eval,
    no_prefix: result.get_bool("no-prefix"),
    concurrency,
    if_present: result.get_bool("if-present"),
    output: output_format_parse(result),
  });
  Ok(())
}

fn bench_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  flags.type_check_mode = TypeCheckMode::Local;
  runtime_args_parse(result, flags, true, false)?;
  ext_arg_parse(result, flags);

  // bench always uses --no-prompt
  flags.permissions.no_prompt = true;

  let json = result.get_bool("json");
  let ignore = result
    .get_many("ignore")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let filter = result.get_one("filter").map(|s| s.to_string());
  let include = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let no_run = result.get_bool("no-run");

  flags.watch = watch_arg_parse_with_paths(result);
  flags.subcommand = EndeSubcommand::Bench(BenchFlags {
    files: FileFlags { include, ignore },
    filter,
    json,
    no_run,
    permit_no_files: result.get_bool("permit-no-files"),
  });
  Ok(())
}

fn compile_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  flags.type_check_mode = TypeCheckMode::Local;
  runtime_args_parse(result, flags, true, false)?;

  let source_file = result
    .get_one("source_file")
    .map(|s| s.to_string())
    .unwrap_or_default();
  let output = result.get_one("output").map(|s| s.to_string());
  let target = result.get_one("target").map(|s| s.to_string());
  let icon = result.get_one("icon").map(|s| s.to_string());
  let no_terminal = result.get_bool("no-terminal");
  let eszip = result.get_bool("eszip-internal-do-not-use");
  let self_extracting = result.get_bool("self-extracting");

  let include = result
    .get_many("include")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let exclude = result
    .get_many("exclude")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  ext_arg_parse(result, flags);
  flags.code_cache_enabled = !result.get_bool("no-code-cache");

  // Trailing args are the compile args
  let args = result.trailing.clone();

  flags.watch = watch_arg_parse(result);
  flags.subcommand = EndeSubcommand::Compile(CompileFlags {
    source_file,
    output,
    args,
    target,
    no_terminal,
    icon,
    include,
    exclude,
    eszip,
    self_extracting,
    app_name: result.get_one("app-name").map(|s| s.to_string()),
    engine: result
      .get_one("engine")
      .map(|value| value.parse().expect("engine is validated by the parser"))
      .unwrap_or_default(),
  });
  Ok(())
}

fn coverage_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  let threshold = match result.get_one("threshold") {
    Some(s) => match s.parse::<u32>() {
      Ok(v) if v <= 100 => Some(v),
      _ => {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!("invalid value '{s}' for '--threshold': expected 0-100"),
        ));
      }
    },
    None => None,
  };
  let files = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_else(|| vec!["coverage".to_string()]);
  let ignore = result
    .get_many("ignore")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let include = result
    .get_many("include")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_else(|| vec!["^file:".to_string()]);
  let exclude = result
    .get_many("exclude")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_else(|| vec![r"test\.(js|mjs|ts|jsx|tsx)$".to_string()]);

  let r#type = if result.get_bool("lcov") {
    CoverageType::Lcov
  } else if result.get_bool("html") {
    CoverageType::Html
  } else if result.get_bool("detailed") {
    CoverageType::Detailed
  } else {
    CoverageType::Summary
  };

  let output = result.get_one("output").map(|s| s.to_string());

  flags.subcommand = EndeSubcommand::Coverage(CoverageFlags {
    files: FileFlags {
      include: files,
      ignore,
    },
    output,
    include,
    exclude,
    r#type,
    threshold,
  });
  Ok(())
}

fn repl_parse(
  result: &ParseResult,
  flags: &mut Flags,
  is_default: bool,
) -> Result<(), CliError> {
  compile_args_without_check_parse(result, flags);
  cached_only_arg_parse(result, flags);
  permission_args_parse(result, flags)?;
  inspect_arg_parse(result, flags)?;
  location_arg_parse(result, flags);
  v8_flags_arg_parse(result, flags);
  seed_arg_parse(result, flags);
  enable_testing_features_arg_parse(result, flags);
  env_file_arg_parse(result, flags);
  trace_ops_parse(result, flags);

  let eval_files = result
    .get_many("eval-file")
    .map(|v| v.iter().map(|s| s.to_string()).collect());

  let eval = result.get_one("eval").map(|s| s.to_string());
  let json = result.get_bool("json");

  let repl_flags = ReplFlags {
    eval_files,
    eval,
    is_default_command: is_default,
    json,
  };

  // If user runs bare `ende`, allow all permissions.
  if repl_flags.is_default_command {
    flags.permissions.allow_all = true;
  }

  flags.subcommand = EndeSubcommand::Repl(repl_flags);
  Ok(())
}

fn install_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  runtime_args_parse(result, flags, true, true)?;

  let global = result.get_bool("global");

  if global {
    let root = result.get_one("root").map(|s| s.to_string());
    let force = result.get_bool("force");
    let compile = result.get_bool("compile");
    let name = result.get_one("name").map(|s| s.to_string());
    let module_urls = result
      .get_many("cmd")
      .map(|v| v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
      .unwrap_or_default();
    // (Ende only.) Nothing to install is a usage error; it used to exit 0
    // having done nothing.
    if module_urls.is_empty() {
      return Err(CliError::new(
        CliErrorKind::MissingRequired,
        "ende install -g needs a package or a URL to install.\n  Usage: ende install -g [OPTIONS] <PACKAGE> [ARGS]...\n  Example: ende install -g -N jsr:@ende/http/file-server\n  See `ende install --help` for the options.",
      ));
    }
    let args = result.trailing.clone();

    flags.subcommand =
      EndeSubcommand::Install(InstallFlags::Global(InstallFlagsGlobal {
        name,
        module_urls,
        args,
        root,
        force,
        compile,
      }));
    return Ok(());
  }

  // Permission flags (other than --allow-import) are only valid for global installs.
  {
    let perm_flags = [
      "allow-all",
      "allow-read",
      "deny-read",
      "allow-write",
      "deny-write",
      "allow-net",
      "deny-net",
      "allow-env",
      "deny-env",
      "allow-run",
      "deny-run",
      "allow-sys",
      "deny-sys",
      "allow-ffi",
      "deny-ffi",
    ];
    for flag in &perm_flags {
      if result.contains(flag) {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          "Note: Permission flags can only be used in a global setting\n\
             Use `ende install -g --allow-net jsr:@ende/fs` instead",
        ));
      }
    }
  }

  let lockfile_only = result.get_bool("lockfile-only");

  if result.get_bool("entrypoint") {
    // `--entrypoint` is a boolean flag; the entrypoints are the positional
    // `cmd` args (mirrors clap).
    let entrypoints: Vec<String> = result
      .get_many("cmd")
      .map(|v| v.iter().map(|s| s.to_string()).collect())
      .unwrap_or_default();
    flags.subcommand = EndeSubcommand::Install(InstallFlags::Local(
      InstallFlagsLocal::Entrypoints(InstallEntrypointsFlags {
        entrypoints,
        lockfile_only,
        approve: Some(result.get_bool("yes")),
      }),
    ));
  } else if let Some(packages) = result.get_many("cmd") {
    if !packages.is_empty() {
      // Adding packages needs a config to write them to; `--no-config`
      // disables that. Mirror clap's guard.
      if matches!(flags.config_flag, ConfigFlag::Disabled) {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          "ende install can't be used to add packages if `--no-config` is passed.",
        )
        .with_suggestion(
          "to cache the packages without adding to a config, pass the `--entrypoint` flag",
        ));
      }
      flags.subcommand = EndeSubcommand::Install(InstallFlags::Local(
        InstallFlagsLocal::Add(AddFlags {
          packages: packages.iter().map(|s| s.to_string()).collect(),
          no_save: result.get_bool("no-save"),
          lockfile_only,
          save_exact: result.get_bool("save-exact"),
          unscoped: result.get_bool("unscoped"),
        }),
      ));
    } else {
      flags.subcommand = EndeSubcommand::Install(InstallFlags::Local(
        InstallFlagsLocal::TopLevel(InstallTopLevelFlags {
          lockfile_only,
          yes: result.get_bool("yes"),
        }),
      ));
    }
  } else {
    flags.subcommand = EndeSubcommand::Install(InstallFlags::Local(
      InstallFlagsLocal::TopLevel(InstallTopLevelFlags {
        lockfile_only,
        yes: result.get_bool("yes"),
      }),
    ));
  }
  Ok(())
}

fn uninstall_parse(result: &ParseResult, flags: &mut Flags) {
  lock_args_parse(result, flags);

  let global = result.get_bool("global");
  let packages = result
    .get_many("packages")
    .map(|v| v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    .unwrap_or_default();

  let kind = if global {
    let root = result.get_one("root").map(|s| s.to_string());
    UninstallKind::Global(UninstallFlagsGlobal { packages, root })
  } else {
    UninstallKind::Local(RemoveFlags {
      packages,
      lockfile_only: result.get_bool("lockfile-only"),
    })
  };

  flags.subcommand = EndeSubcommand::Uninstall(UninstallFlags { kind });
}

fn completions_parse(result: &ParseResult, flags: &mut Flags) {
  let shell = result
    .get_one("shell")
    .map(|s| s.to_string())
    .unwrap_or_else(|| "bash".to_string());
  // Dynamic completions (bash/fish/zsh) are generated CLI-side; only record
  // the target shell here. Other shells fall back to static generation.
  if result.get_bool("dynamic")
    && matches!(shell.as_str(), "bash" | "fish" | "zsh")
  {
    flags.subcommand =
      EndeSubcommand::Completions(CompletionsFlags::Dynamic { shell });
    return;
  }
  let buf = crate::completions::generate(&shell, &crate::defs::ENDE_ROOT);
  flags.subcommand = EndeSubcommand::Completions(CompletionsFlags::Static(
    buf.into_boxed_slice(),
  ));
}

fn init_parse(result: &ParseResult, flags: &mut Flags) -> Result<(), CliError> {
  let lib = result.get_bool("lib");
  let serve = result.get_bool("serve");
  let empty = result.get_bool("empty");
  let yes = result.get_bool("yes");

  let use_jsr = result.get_bool("jsr");

  let mut dir = None;
  let mut package = None;
  let mut package_args = vec![];

  if let Some(args) = result.get_many("args")
    && !args.is_empty()
  {
    let name = args[0].clone();
    let rest: Vec<String> = args[1..].iter().map(|s| s.to_string()).collect();

    if use_jsr {
      package = Some(format!(
        "jsr:{}",
        name.strip_prefix("jsr:").unwrap_or(&name)
      ));
      package_args = rest;
    } else {
      // (Ende only.) Init's own flags after the folder were parsed by
      // `init_flags_after_dir`.
      dir = Some(name);
    }
  } else if use_jsr {
    return Err(CliError::new(
      CliErrorKind::MissingRequired,
      "Missing package name for --jsr.",
    ));
  }

  flags.subcommand = EndeSubcommand::Init(InitFlags {
    package,
    package_args,
    dir,
    lib,
    serve,
    empty,
    yes,
  });
  Ok(())
}

fn create_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  let package = result
    .get_one("package")
    .map(|s| s.to_string())
    .unwrap_or_default();
  let use_jsr = result.get_bool("jsr");
  // Extra package args are only accepted after `--` (clap's `last(true)`),
  // so they arrive via `result.trailing`.
  let package_args: Vec<String> = result.trailing.clone();

  let package = normalize_create_package_name(package, use_jsr)?;

  flags.subcommand = EndeSubcommand::Init(InitFlags {
    package: Some(package),
    package_args,
    dir: None,
    lib: false,
    serve: false,
    empty: false,
    yes: result.get_bool("yes"),
  });
  Ok(())
}

fn normalize_create_package_name(
  package: String,
  use_jsr: bool,
) -> Result<String, CliError> {
  if let Some(name) = package.strip_prefix("jsr:") {
    if name.is_empty() {
      Err(CliError::new(
        CliErrorKind::InvalidValue,
        "Missing package name after 'jsr:' prefix.",
      ))
    } else {
      Ok(package)
    }
  } else if package.starts_with("npm:") {
    Err(CliError::new(
      CliErrorKind::InvalidValue,
      format!("npm packages are not supported in Ende (found '{package}')."),
    ))
  } else if use_jsr {
    Ok(format!("jsr:{package}"))
  } else {
    Err(CliError::new(
      CliErrorKind::InvalidValue,
      "Missing `jsr:` prefix. For example: `ende create jsr:@scope/init`, or pass `--jsr`.",
    ))
  }
}

fn publish_parse(result: &ParseResult, flags: &mut Flags) {
  flags.type_check_mode = TypeCheckMode::Local;
  no_check_arg_parse(result, flags);
  check_arg_parse(result, flags);
  config_args_parse(result, flags);

  flags.subcommand = EndeSubcommand::Publish(PublishFlags {
    token: result.get_one("token").map(|s| s.to_string()),
    token_file: result.get_one("token-file").map(|s| s.to_string()),
    dry_run: result.get_bool("dry-run"),
    allow_slow_types: result.get_bool("allow-slow-types"),
    allow_dirty: result.get_bool("allow-dirty"),
    no_provenance: result.get_bool("no-provenance"),
    set_version: result.get_one("set-version").map(|s| s.to_string()),
  });
}

fn add_parse(result: &ParseResult, flags: &mut Flags) {
  allow_and_deny_import_parse(result, flags);
  min_dep_age_arg_parse(result, flags);
  lock_args_parse(result, flags);
  env_file_arg_parse(result, flags);

  let packages = result
    .get_many("packages")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  flags.subcommand = EndeSubcommand::Add(AddFlags {
    packages,
    no_save: result.get_bool("no-save"),
    lockfile_only: result.get_bool("lockfile-only"),
    save_exact: result.get_bool("save-exact"),
    unscoped: result.get_bool("unscoped"),
  });
}

fn desktop_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  flags.type_check_mode = TypeCheckMode::Local;
  runtime_args_parse(result, flags, true, true)?;
  ext_arg_parse(result, flags);
  flags.code_cache_enabled = !result.get_bool("no-code-cache");

  let mut script = result
    .get_many("script_arg")
    .map(|v| v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    .unwrap_or_default()
    .into_iter();
  // Bare `ende desktop` defaults to "." so config discovery starts in the
  // current directory; the command then fails asking for an entrypoint.
  let source_file = script.next().unwrap_or_else(|| ".".to_string());
  let args = script.collect();

  // `--compress` (bare) defaults to xz; the `lzma` alias normalizes to xz.
  let compress = if result.contains("compress") {
    result
      .get_one("compress")
      .map(|c| if c == "lzma" { "xz" } else { c }.to_string())
  } else {
    None
  };
  let inspect_renderer = if result.contains("inspect-renderer") {
    result
      .get_one("inspect-renderer")
      .map(parse_socket_addr)
      .transpose()?
  } else {
    None
  };
  let include = result
    .get_many("include")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let exclude = result
    .get_many("exclude")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  flags.subcommand = EndeSubcommand::Desktop(DesktopFlags {
    source_file,
    output: result.get_one("output").map(|s| s.to_string()),
    args,
    target: result.get_one("target").map(|s| s.to_string()),
    icon: result
      .get_one("icon")
      .map(|s| IconConfig::Single(s.to_string())),
    include,
    exclude,
    hmr: result.get_bool("hmr"),
    backend: result.get_one("backend").map(|s| s.to_string()),
    all_targets: result.get_bool("all-targets"),
    identifier: None,
    display_name: None,
    deep_links: Vec::new(),
    codesign_identity: None,
    inspect_renderer,
    compress,
    engine: result
      .get_one("engine")
      .map(|value| value.parse().expect("engine is validated by the parser"))
      .unwrap_or_default(),
  });
  Ok(())
}

fn ci_parse(result: &ParseResult, flags: &mut Flags) {
  env_file_arg_parse(result, flags);
  flags.frozen_lockfile = Some(true);
  flags.subcommand = EndeSubcommand::Ci(CiFlags {});
}

fn bump_version_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  let increment = match result.get_one("increment") {
    None => None,
    Some(s) => Some(match s {
      "major" => VersionIncrement::Major,
      "minor" => VersionIncrement::Minor,
      "patch" => VersionIncrement::Patch,
      "premajor" => VersionIncrement::Premajor,
      "preminor" => VersionIncrement::Preminor,
      "prepatch" => VersionIncrement::Prepatch,
      "prerelease" => VersionIncrement::Prerelease,
      other => {
        return Err(CliError::new(
          CliErrorKind::InvalidValue,
          format!("invalid value '{other}' for '[increment]'"),
        ));
      }
    }),
  };
  let workspace = if result.get_bool("workspace") {
    Some(true)
  } else if result.get_bool("no-workspace") {
    Some(false)
  } else {
    None
  };
  flags.subcommand = EndeSubcommand::BumpVersion(VersionFlags {
    increment,
    workspace,
    start: result.get_one("start").map(|s| s.to_string()),
    base: result.get_one("base").map(|s| s.to_string()),
    import_map: result.get_one("import-map").map(|s| s.to_string()),
    release_notes: result.get_one("release-notes").map(|s| s.to_string()),
    dry_run: result.get_bool("dry-run"),
    config: result.get_one("config").map(|s| s.to_string()),
  });
  Ok(())
}

fn transpile_parse(result: &ParseResult, flags: &mut Flags) {
  let declaration = result.get_bool("declaration");
  // Declaration emit runs tsc, which type-checks local modules unless told
  // otherwise.
  if declaration {
    flags.type_check_mode = TypeCheckMode::Local;
  }
  compile_args_parse(result, flags);
  allow_and_deny_import_parse(result, flags);
  let files = result
    .get_many("file")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let source_map = match result.get_one("source-map") {
    Some("inline") => SourceMapMode::Inline,
    Some("separate") => SourceMapMode::Separate,
    _ => SourceMapMode::None,
  };
  flags.subcommand = EndeSubcommand::Transpile(TranspileFlags {
    files,
    output: result.get_one("output").map(|s| s.to_string()),
    output_dir: result.get_one("outdir").map(|s| s.to_string()),
    declaration,
    source_map,
  });
}

fn why_parse(result: &ParseResult, flags: &mut Flags) {
  lock_args_parse(result, flags);
  env_file_arg_parse(result, flags);
  let package = result.get_one("package").map(|s| s.to_string());
  flags.subcommand = EndeSubcommand::Why(WhyFlags {
    package: package.unwrap_or_default(),
    output: output_format_parse(result),
  });
}

fn grants_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  // (Ende only.) `ende audit` is the old name; it still works, for a
  // release.
  if result.subcommand_as_typed.as_deref() == Some("audit")
    && flags
      .log_level
      .is_none_or(|level| level >= log::Level::Warn)
  {
    // use eprintln instead of log::warn because logging hasn't been initialized yet
    #[allow(clippy::print_stderr, reason = "can't use log crate yet")]
    {
      eprintln!(
        "{} `ende audit` is now `ende grants`; the old name will go away in a later release.",
        ende_runtime::colors::yellow("Warning")
      );
    }
  }
  compile_args_without_check_parse(result, flags);
  permission_args_parse(result, flags)?;
  let files = result
    .get_many("files")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  flags.subcommand = EndeSubcommand::Grants(GrantsFlags {
    files,
    json: result.get_bool("json"),
  });
  Ok(())
}

fn remove_parse(result: &ParseResult, flags: &mut Flags) {
  lock_args_parse(result, flags);
  min_dep_age_arg_parse(result, flags);
  let packages: Vec<String> = result
    .get_many("packages")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();

  // `ende remove --global <name>...` is an alias for `ende uninstall
  // --global <name>...`: it removes globally installed executables rather
  // than dependencies from the configuration file, so route it through the
  // same subcommand the uninstaller uses.
  if result.get_bool("global") {
    let root = result.get_one("root").map(|s| s.to_string());
    flags.subcommand = EndeSubcommand::Uninstall(UninstallFlags {
      kind: UninstallKind::Global(UninstallFlagsGlobal { packages, root }),
    });
    return;
  }

  flags.subcommand = EndeSubcommand::Remove(RemoveFlags {
    packages,
    lockfile_only: result.get_bool("lockfile-only"),
  });
}

fn outdated_parse(result: &ParseResult, flags: &mut Flags, is_update: bool) {
  let filters = result
    .get_many("filters")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  let recursive = result.get_bool("recursive");

  let update_flag = result.get_bool("update");
  let kind = if is_update || update_flag {
    let latest = result.get_bool("latest");
    let interactive = result.get_bool("interactive");
    OutdatedKind::Update {
      latest,
      interactive,
      lockfile_only: result.get_bool("lockfile-only"),
    }
  } else {
    let compatible = result.get_bool("compatible");
    OutdatedKind::PrintOutdated { compatible }
  };

  flags.subcommand = EndeSubcommand::Outdated(OutdatedFlags {
    filters,
    recursive,
    kind,
    output: output_format_parse(result),
  });

  lock_args_parse(result, flags);
  min_dep_age_arg_parse(result, flags);
}

fn clean_parse(result: &ParseResult, flags: &mut Flags) {
  let mut except_paths = Vec::new();
  if result.get_bool("except") {
    except_paths = result
      .get_many("except-paths")
      .map(|v| v.iter().map(|s| s.to_string()).collect())
      .unwrap_or_default();
    flags.cached_only = true;
    vendor_dir_arg_parse(result, flags);
  }
  let dry_run = result.get_bool("dry-run");

  flags.subcommand = EndeSubcommand::Clean(CleanFlags {
    except_paths,
    dry_run,
  });
}

fn list_parse(result: &ParseResult, flags: &mut Flags) {
  let filters = result
    .get_many("filters")
    .map(|v| v.iter().map(|s| s.to_string()).collect())
    .unwrap_or_default();
  flags.subcommand = EndeSubcommand::List(ListFlags {
    recursive: result.get_bool("recursive"),
    depth: result
      .get_one("depth")
      .and_then(|s| s.parse::<u16>().ok())
      .unwrap_or(0),
    filters,
    output: output_format_parse(result),
  });
}

/// (Ende only.) `--json` or `--plain`, for the commands that have them.
fn output_format_parse(result: &ParseResult) -> OutputFormat {
  if result.get_bool("json") {
    OutputFormat::Json
  } else if result.get_bool("plain") {
    OutputFormat::Plain
  } else {
    OutputFormat::Human
  }
}

fn link_parse(result: &ParseResult, flags: &mut Flags) {
  lock_args_parse(result, flags);
  flags.subcommand = EndeSubcommand::Link(LinkFlags {
    paths: result
      .get_many("paths")
      .map(|v| v.iter().map(|s| s.to_string()).collect())
      .unwrap_or_default(),
    lockfile_only: result.get_bool("lockfile-only"),
  });
}

fn unlink_parse(result: &ParseResult, flags: &mut Flags) {
  lock_args_parse(result, flags);
  flags.subcommand = EndeSubcommand::Unlink(UnlinkFlags {
    names_or_paths: result
      .get_many("names_or_paths")
      .map(|v| v.iter().map(|s| s.to_string()).collect())
      .unwrap_or_default(),
    lockfile_only: result.get_bool("lockfile-only"),
  });
}

fn types_parse(flags: &mut Flags) {
  flags.subcommand = EndeSubcommand::Types;
}

fn lsp_parse(flags: &mut Flags) {
  flags.subcommand = EndeSubcommand::Lsp;
}

fn vendor_parse(flags: &mut Flags) {
  flags.subcommand = EndeSubcommand::Vendor;
}

fn x_parse(result: &ParseResult, flags: &mut Flags) -> Result<(), CliError> {
  // (Ende only.) A bare `--install-alias` means `dx`, as its help says (the
  // parser applies no default to a flag given without a value).
  let kind = if result.contains("install-alias") {
    let name = match result.get_one("install-alias").unwrap_or("dx") {
      "dx" => EndeXShimName::Dx,
      "endex" => EndeXShimName::Endex,
      "dnx" => EndeXShimName::Dnx,
      other => EndeXShimName::Other(other.to_string()),
    };
    XFlagsKind::InstallAlias(name)
  } else {
    let (command, rest) = result
      .get_many("script_arg")
      .unwrap_or_default()
      .split_first()
      .expect("the parser requires the package unless --install-alias");
    let yes = result.get_bool("yes");
    runtime_args_parse(result, flags, true, true)?;
    permission_args_parse(result, flags)?;
    flags.argv.extend(rest.iter().cloned());
    XFlagsKind::Command(XCommandFlags {
      yes,
      command: command.clone(),
      package: result.get_one("package").map(|s| s.to_string()),
    })
  };

  if !flags.permissions.has_permission() && flags.permission_set.is_none() {
    flags.permissions.allow_all = true;
  }
  flags.subcommand = EndeSubcommand::X(XFlags { kind });
  Ok(())
}

fn json_reference_parse(flags: &mut Flags) {
  // Build a JSON representation of all commands from our static definitions.
  // This replaces the clap-based json_reference_parse.
  let root = &crate::defs::ENDE_ROOT;
  let json_str = serialize_command_def(root, true);
  let json = ende_core::serde_json::from_str(&json_str)
    .unwrap_or_else(|_| ende_core::serde_json::Value::Null);
  flags.subcommand = EndeSubcommand::JSONReference(JSONReferenceFlags { json });
}

fn serialize_command_def(cmd: &crate::CommandDef, top_level: bool) -> String {
  use std::fmt::Write;
  let mut out = String::new();
  out.push('{');

  // name
  write!(out, "\"name\":{}", json_escape(cmd.name)).unwrap();

  // about
  write!(
    out,
    ",\"about\":{}",
    json_escape_option(if cmd.about.is_empty() {
      None
    } else {
      Some(cmd.about)
    })
  )
  .unwrap();

  // usage
  let usage = format!("Usage: {}", cmd.name);
  write!(out, ",\"usage\":{}", json_escape(&usage)).unwrap();

  // args
  let args: Vec<&crate::ArgDef> = if top_level {
    cmd.all_args().filter(|a| a.global && !a.hidden).collect()
  } else {
    cmd.all_args().filter(|a| !a.global && !a.hidden).collect()
  };

  out.push_str(",\"args\":[");
  for (i, arg) in args.iter().enumerate() {
    if i > 0 {
      out.push(',');
    }
    out.push('{');
    write!(out, "\"name\":{}", json_escape(arg.name)).unwrap();
    if let Some(short) = arg.short {
      write!(out, ",\"short\":\"{}\"", short).unwrap();
    } else {
      out.push_str(",\"short\":null");
    }
    if let Some(long) = arg.long {
      write!(out, ",\"long\":{}", json_escape(long)).unwrap();
    } else {
      out.push_str(",\"long\":null");
    }
    write!(out, ",\"required\":{}", arg.required).unwrap();
    write!(
      out,
      ",\"help\":{}",
      json_escape_option(if arg.help.is_empty() {
        None
      } else {
        Some(arg.help)
      })
    )
    .unwrap();
    out.push_str(",\"help_heading\":null");

    // usage string
    let mut usage = String::new();
    if let Some(short) = arg.short {
      write!(usage, "-{}", short).unwrap();
      if arg.long.is_some() {
        usage.push_str(", ");
      }
    }
    if let Some(long) = arg.long {
      write!(usage, "--{}", long).unwrap();
    }
    write!(out, ",\"usage\":{}", json_escape(&usage)).unwrap();

    out.push('}');
  }
  out.push(']');

  // subcommands
  out.push_str(",\"subcommands\":[");
  let visible_subs: Vec<&crate::CommandDef> = cmd
    .subcommands
    .iter()
    .filter(|s| !s.name.starts_with("json_reference") && s.name != "help")
    .collect();
  for (i, sub) in visible_subs.iter().enumerate() {
    if i > 0 {
      out.push(',');
    }
    out.push_str(&serialize_command_def(sub, false));
  }
  out.push(']');

  out.push('}');
  out
}

fn json_escape(s: &str) -> String {
  let mut out = String::with_capacity(s.len() + 2);
  out.push('"');
  for c in s.chars() {
    match c {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      c if c < '\u{20}' => {
        use std::fmt::Write;
        write!(out, "\\u{:04x}", c as u32).unwrap();
      }
      c => out.push(c),
    }
  }
  out.push('"');
  out
}

fn json_escape_option(s: Option<&str>) -> String {
  match s {
    Some(s) => json_escape(s),
    None => "null".to_string(),
  }
}

fn help_subcommand_parse(
  result: &ParseResult,
  flags: &mut Flags,
) -> Result<(), CliError> {
  let root = &crate::defs::ENDE_ROOT;
  let cmd = match result.get_one("subcommand") {
    // (Ende only.) Help for a command that doesn't exist is a usage error,
    // not the top-level help.
    Some(name) => root
      .find_subcommand(name)
      .ok_or_else(|| crate::error::unknown_command(name, root, None))?,
    None => root,
  };
  let help_text = crate::help::render_help(cmd);
  flags.subcommand = EndeSubcommand::Help(HelpFlags { help: help_text });
  Ok(())
}
