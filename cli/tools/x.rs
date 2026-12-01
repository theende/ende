// Copyright 2018-2026 the Deno authors. MIT license.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use deno_semver::jsr::JsrPackageReqReference;
use deno_semver::package::PackageReq;
use ende_cache_dir::file_fetcher::CacheSetting;
use ende_config::ende_json::MinimumDependencyAgeConfig;
use ende_config::ende_json::NewestDependencyDate;
use ende_core::anyhow;
use ende_core::anyhow::Context;
use ende_core::error::AnyError;
use ende_core::serde_json;

use crate::args::CliOptions;
use crate::args::ConfigFlag;
use crate::args::EndeXShimName;
use crate::args::Flags;
use crate::args::FlagsExt;
use crate::args::XFlags;
use crate::args::XFlagsKind;
use crate::factory::CliFactory;
use crate::tools::pm::CacheTopLevelDepsOptions;
use crate::util::console::ConfirmOptions;
use crate::util::console::Confirmation;
use crate::util::console::confirm_or_cancel;
use crate::util::fs::canonicalize_path;

/// Renders the `--minimum-dependency-age` argument for the re-run `ende run`
/// subprocess, but only when the user passed the flag EXPLICITLY on the CLI.
///
/// `ende x` executes the target as an `ende run <target>` subprocess in the
/// user's cwd, so it re-discovers the cwd `ende.json` `minimumDependencyAge`
/// (including its `exclude`) exactly as a plain
/// `ende run <target>` would. The only thing that subprocess can't observe is
/// an explicit CLI flag, so we forward just that — rendering the EXPLICIT value
/// (never a computed effective policy). Forwarding a config-derived scalar
/// would override the natively-discovered policy and drop its `exclude`,
/// diverging from `ende run` (issue #35991). An explicit flag carries
/// empty-`exclude` semantics, same as `ende run --minimum-dependency-age=...`.
fn minimum_dependency_age_flag_arg(flags: &Flags) -> Option<String> {
  let value = match flags.minimum_dependency_age? {
    NewestDependencyDate::Disabled => "0".to_string(),
    NewestDependencyDate::Enabled(date) => date.to_rfc3339(),
  };
  Some(format!("--minimum-dependency-age={}", value))
}

/// Renders the user's explicit `--config`/`--no-config` selection for the re-run
/// `ende run <target>` subprocess argv.
///
/// The subprocess re-resolves the target from the user's cwd, so it only
/// auto-discovers a cwd `ende.json`. When the user selected a config that is NOT
/// auto-discoverable (an explicit `--config=<path>` outside cwd), that policy —
/// including any `minimumDependencyAge` — would be dropped by the subprocess,
/// diverging from `ende run --config=<path> <target>` (issue #35991). Forward it:
/// - `Path(p)` -> `--config=<abs>` (made absolute, but WITHOUT resolving
///   symlinks, so it is robust regardless of the child's cwd).
/// - `Disabled` -> `--no-config`.
/// - `Discover` -> nothing; the subprocess auto-discovers the cwd config itself.
fn config_flag_arg(flags: &Flags, initial_cwd: &Path) -> Option<String> {
  match &flags.config_flag {
    ConfigFlag::Discover => None,
    ConfigFlag::Disabled => Some("--no-config".to_string()),
    ConfigFlag::Path(path) => {
      let path = Path::new(path);
      let abs = if path.is_absolute() {
        std::borrow::Cow::Borrowed(path)
      } else {
        std::borrow::Cow::Owned(initial_cwd.join(path))
      };
      // Make the path absolute WITHOUT resolving symlinks (lexical normalization
      // only). Canonicalizing would resolve a symlinked config to its target, so
      // relative config members (permission set paths, `imports`, lock path,
      // ...) would then resolve relative to the target's directory instead of
      // the path the user supplied — diverging from `ende run --config=<path>`.
      let abs = deno_path_util::normalize_path(abs);
      Some(format!("--config={}", abs.display()))
    }
  }
}

/// Like [`config_flag_arg`], but for re-run sites whose child does NOT
/// auto-discover the user's cwd `ende.json`, so an original `ConfigFlag::Discover`
/// must be resolved to the discovered config path and forwarded explicitly
/// (issue #35991): the jsr/URL re-run executes a `jsr:`/`data:`/`http(s):` main
/// module, and `ende run` disables config discovery entirely for a non-`file:`
/// entrypoint, so the child would drop the cwd policy (`minimumDependencyAge`,
/// permission sets, ...) that the isolated install already honored.
///
/// Resolving `Discover` to the discovered config keeps install and re-run
/// consistent and matches applying the user's cwd policy. Explicit `Path`/
/// `Disabled` selections are forwarded exactly as [`config_flag_arg`] does.
fn config_flag_arg_carrying_discovered(
  flags: &Flags,
  cli_options: &crate::args::CliOptions,
) -> Option<String> {
  if matches!(flags.config_flag, ConfigFlag::Discover) {
    return cli_options
      .start_dir
      .member_or_root_ende_json()
      .and_then(|config| {
        deno_path_util::url_to_file_path(&config.specifier).ok()
      })
      .map(|path| format!("--config={}", path.display()));
  }
  config_flag_arg(flags, cli_options.initial_cwd())
}

/// Renders the user's explicit `-P`/`--permission-set=<name>` selection for the
/// re-run `ende run <target>` subprocess argv.
///
/// A permission set is resolved from the (discovered or explicit) config file at
/// runtime and is NOT baked into `flags.permissions`, so `to_permission_args()`
/// does not forward it. Without forwarding the selection, the subprocess would
/// run with no permission set and fail with `NotCapable`, diverging from
/// `ende run --permission-set=<name> <target>` (issue #35991). A bare `-P`
/// resolves to `Some("")` (the default set), which round-trips as
/// `--permission-set=`.
fn permission_set_flag_arg(flags: &Flags) -> Option<String> {
  flags
    .permission_set
    .as_ref()
    .map(|name| format!("--permission-set={}", name))
}

/// Computes the extra `ende run` arguments that carry the user's ORIGINAL CLI
/// selections into a re-run subprocess argv: the explicit
/// `--minimum-dependency-age` flag, the `--config`/`--no-config` selection
/// (passed in as `config_arg`, rendered by `config_flag_arg_carrying_discovered`),
/// and the `-P`/`--permission-set` selection.
///
/// These MUST be computed from the user's original `flags`/`cli_options`, never
/// from the internal flags used for auto-install: those overwrite
/// `config_flag` with a generated temp `ende.json` path (see
/// `autoinstall_package::make_new_flags`), which would forward the internal
/// config instead of the user's explicit `--config` — or forward a config at all
/// when the user relied on auto-discovery (issue #35991).
fn forwarded_run_args(
  flags: &Flags,
  config_arg: Option<String>,
) -> Vec<String> {
  let mut args = Vec::new();
  if let Some(arg) = minimum_dependency_age_flag_arg(flags) {
    args.push(arg);
  }
  if let Some(arg) = config_arg {
    args.push(arg);
  }
  if let Some(arg) = permission_set_flag_arg(flags) {
    args.push(arg);
  }
  args
}

/// Serializes the effective minimum dependency age policy (age + exclude) into
/// the object form understood by `to_minimum_dependency_age_config`, so the
/// full policy can be written into the generated temp `ende.json` used for
/// installing. The temp workspace uses a config override and therefore can't
/// see the user's cwd config, so the policy must travel with it.
fn minimum_dependency_age_config_json(
  config: &MinimumDependencyAgeConfig,
) -> Option<serde_json::Value> {
  let age = match config.age? {
    NewestDependencyDate::Disabled => "0".to_string(),
    NewestDependencyDate::Enabled(date) => date.to_rfc3339(),
  };
  Some(serde_json::json!({
    "age": age,
    "exclude": config.exclude,
  }))
}

fn run_js_file(
  main_module: &ende_core::url::Url,
  ende_args: &[String],
  argv: &[String],
) -> Result<i32, AnyError> {
  let ende_exe = std::env::current_exe()
    .and_then(|p| canonicalize_path(&p))
    .context("Failed to get current executable path")?;

  let mut args: Vec<std::ffi::OsString> = vec!["run".into()];
  args.extend(ende_args.iter().map(|s| s.into()));
  args.push(main_module.as_str().into());
  args.extend(argv.iter().map(|s| s.into()));

  let mut command = std::process::Command::new(ende_exe);
  command.args(&args);

  #[cfg(unix)]
  {
    use std::os::unix::process::CommandExt;
    Err(command.exec().into())
  }
  #[cfg(not(unix))]
  {
    let mut child =
      command.spawn().context("Failed to spawn ende subprocess")?;
    let status = child.wait().context("Failed to wait for ende subprocess")?;
    Ok(status.code().unwrap_or(1))
  }
}

enum XTempDir {
  Existing(PathBuf),
  New(PathBuf),
}
impl XTempDir {
  fn path(&self) -> &PathBuf {
    match self {
      XTempDir::Existing(path) => path,
      XTempDir::New(path) => path,
    }
  }
}

fn create_package_temp_dir(
  prefix: Option<&str>,
  package_req: &PackageReq,
  reload: bool,
  ende_dir: &Path,
  min_dep_age_config: &MinimumDependencyAgeConfig,
) -> Result<XTempDir, AnyError> {
  let mut package_req_folder = String::from(prefix.unwrap_or(""));
  package_req_folder.push_str(
    &package_req
      .to_string()
      .replace("/", "__")
      .replace(">", "gt")
      .replace("<", "lt"),
  );
  let temp_dir = ende_dir.join("ende_x_cache").join(package_req_folder);
  if temp_dir.exists() {
    if reload
      || !temp_dir
        .join(ende_config::ende_json::LOCKFILE_NAME)
        .exists()
    {
      std::fs::remove_dir_all(&temp_dir)?;
    } else {
      let temp_dir = canonicalize_path(&temp_dir).unwrap_or(temp_dir);
      return Ok(XTempDir::Existing(temp_dir));
    }
  }
  std::fs::create_dir_all(&temp_dir)?;
  let ende_json_path =
    temp_dir.join(ende_config::ende_json::DEFAULT_CONFIG_FILE_NAME);
  let mut ende_json_value = serde_json::json!({});
  if let Some(min_dep_age) =
    minimum_dependency_age_config_json(min_dep_age_config)
  {
    ende_json_value
      .as_object_mut()
      .unwrap()
      .insert("minimumDependencyAge".to_string(), min_dep_age);
  }
  std::fs::write(&ende_json_path, serde_json::to_string(&ende_json_value)?)?;

  let temp_dir = canonicalize_path(&temp_dir).unwrap_or(temp_dir);
  Ok(XTempDir::New(temp_dir))
}

/// The script an alias that isn't a built-in name runs.
#[cfg(unix)]
const SHIM_SCRIPT: &str = r##"#!/bin/sh
SCRIPT_DIR="$(dirname -- "$(readlink -f -- "$0")")"
exec "$SCRIPT_DIR/ende" x "$@"
"##;

#[cfg(windows)]
const SHIM_SCRIPT: &str = r##"@echo off
"%~dp0ende.exe" x %*
exit /b %ERRORLEVEL%
"##;

/// (Ende only.) Whether `path` holds nothing, or an alias of the `ende` in
/// `out_dir`: a link to it, or the shim script. Only those are replaced.
fn is_free_or_own_alias(path: &Path, out_dir: &Path) -> std::io::Result<bool> {
  let metadata = match std::fs::symlink_metadata(path) {
    Ok(metadata) => metadata,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
    Err(e) => return Err(e),
  };
  if metadata.is_symlink() {
    if std::fs::read_link(path)? == Path::new("./ende") {
      return Ok(true);
    }
    #[allow(clippy::disallowed_methods, reason = "compares two real paths")]
    let same = match (
      std::fs::canonicalize(path),
      std::fs::canonicalize(out_dir.join("ende")),
    ) {
      (Ok(link), Ok(ende)) => link == ende,
      _ => false,
    };
    return Ok(same);
  }
  Ok(
    metadata.is_file()
      && std::fs::read_to_string(path).is_ok_and(|text| text == SHIM_SCRIPT),
  )
}

fn write_shim(
  out_dir: &Path,
  shim_name: EndeXShimName,
) -> Result<(), AnyError> {
  #[cfg(unix)]
  let out_path = out_dir.join(shim_name.name());
  #[cfg(windows)]
  let out_path = out_dir.join(format!("{}.cmd", shim_name.name()));
  // (Ende only.) Installing again replaces the alias; anything else there
  // is left alone.
  if !is_free_or_own_alias(&out_path, out_dir)? {
    anyhow::bail!(
      "{} exists and isn't an `ende x` alias, so it was left as it is. Remove it, or pick another name with `ende x --install-alias <name>`.",
      out_path.display()
    );
  }
  // Written beside it and renamed over it, which replaces it in one step
  // (two installs at once both succeed), and never writes through an old
  // link to the `ende` binary itself.
  let temp_path =
    out_dir.join(format!(".{}.{}.tmp", shim_name.name(), std::process::id()));
  let _ = std::fs::remove_file(&temp_path);
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    if let EndeXShimName::Other(_) = shim_name {
      std::fs::write(&temp_path, SHIM_SCRIPT.as_bytes())?;
      let mut permissions = std::fs::metadata(&temp_path)?.permissions();
      permissions.set_mode(0o755);
      std::fs::set_permissions(&temp_path, permissions)?;
    } else {
      std::os::unix::fs::symlink("./ende", &temp_path)?;
    }
  }
  #[cfg(windows)]
  std::fs::write(&temp_path, SHIM_SCRIPT)?;
  if let Err(err) = std::fs::rename(&temp_path, &out_path) {
    let _ = std::fs::remove_file(&temp_path);
    return Err(err.into());
  }
  Ok(())
}

pub async fn run(flags: Arc<Flags>, x_flags: XFlags) -> Result<i32, AnyError> {
  let command_flags = match x_flags.kind {
    XFlagsKind::InstallAlias(shim_name) => {
      let exe = std::env::current_exe()?;
      let out_dir = exe.parent().unwrap();
      write_shim(out_dir, shim_name)?;
      return Ok(0);
    }
    // (Ende only.) A missing package is the parser's usage error now.
    XFlagsKind::Command(command) => command,
  };
  let factory = CliFactory::from_flags(flags.clone());
  let cli_options = factory.cli_options()?;
  let unstable_args = cli_options.unstable_args();
  // Extra `ende run` args forwarded to every re-run subprocess, computed ONCE
  // from the user's ORIGINAL flags/cwd (never the internal install flags,
  // whose `config_flag` points at a generated temp ende.json). See
  // `forwarded_run_args` (issue #35991). A jsr:/url main module has config
  // discovery disabled entirely, so an original `Discover` is resolved to the
  // discovered config path and forwarded explicitly, keeping the re-run
  // consistent with the isolated install (see
  // `config_flag_arg_carrying_discovered`).
  let forwarded = forwarded_run_args(
    &flags,
    config_flag_arg_carrying_discovered(&flags, cli_options),
  );

  // When --package is specified, the command is the export name and the
  // package flag specifies which package to install. Combine them into a
  // single specifier like "jsr:@scope/package/export" so the existing
  // resolution flow handles it correctly.
  let effective_command = if let Some(ref package) = command_flags.package {
    format!("{}/{}", package, command_flags.command)
  } else {
    command_flags.command.clone()
  };

  let is_file_like = effective_command.starts_with('.')
    || effective_command.starts_with('/')
    || effective_command.starts_with('~')
    || effective_command.starts_with('\\')
    || Path::new(&effective_command).extension().is_some();
  // (Ende only.) A local file is the wrong kind of argument: a usage error.
  if is_file_like && Path::new(&effective_command).is_file() {
    return Err(crate::args::usage_error(
      "Use 'ende run' to run a local file directly, 'ende x' is intended for running commands from packages.",
    ));
  }

  let thing_to_run = match ende_core::url::Url::parse(&effective_command) {
    Ok(url) => {
      if url.scheme() == "npm" {
        return Err(crate::tools::npm_not_supported_error(&effective_command));
      } else if url.scheme() == "jsr" {
        let req_ref = JsrPackageReqReference::from_specifier(&url)?;
        ReqRefOrUrl::Jsr(req_ref)
      } else {
        ReqRefOrUrl::Url(url)
      }
    }
    Err(ende_core::url::ParseError::RelativeUrlWithoutBase) => {
      let new_command = format!("jsr:{}", effective_command);
      let req_ref = JsrPackageReqReference::from_str(&new_command)?;
      ReqRefOrUrl::Jsr(req_ref)
    }
    Err(e) => {
      return Err(e.into());
    }
  };

  let cache_setting = cli_options.cache_setting();
  let reload = matches!(cache_setting, CacheSetting::ReloadAll);
  // Effective minimum dependency age policy (CLI flag > cwd ende.json >
  // `ENDE_MINIMUM_DEPENDENCY_AGE` > default) resolved from the ORIGINAL factory, i.e. the user's cwd config.
  // This full config (age + exclude) is written into the generated temp
  // ende.json used for installing, since that temp workspace can't see the
  // user's cwd config on its own.
  let min_dep_age_config = factory
    .resolver_factory()?
    .minimum_dependency_age_config()?
    .clone();
  match thing_to_run {
    ReqRefOrUrl::Jsr(jsr_package_req_reference) => {
      autoinstall_package(
        &jsr_package_req_reference,
        &flags,
        reload,
        command_flags.yes,
        &factory.ende_dir()?.root,
        &min_dep_age_config,
        resolve_import_deny_rules(cli_options)?,
      )
      .await?;

      let mut ende_args = flags.to_permission_args();
      ende_args.extend(unstable_args.iter().cloned());
      ende_args.extend(forwarded.iter().cloned());
      let url =
        ende_core::url::Url::parse(&jsr_package_req_reference.to_string())?;
      run_js_file(&url, &ende_args, &flags.argv)
    }
    ReqRefOrUrl::Url(url) => {
      let mut ende_args = flags.to_permission_args();
      ende_args.extend(unstable_args.iter().cloned());
      ende_args.extend(forwarded.iter().cloned());
      run_js_file(&url, &ende_args, &flags.argv)
    }
  }
}

/// The user's `--deny-import` rules, resolved against the config the user
/// actually selected.
///
/// The auto-install below runs against a generated temp `ende.json`, which
/// cannot see a `-P` set defined in the user's config. Resolving the rules
/// against the user's own options and baking them into the internal flags
/// keeps the deny list — which decides what code may be downloaded at all —
/// in force for that install, and lets
/// `import_deny_permissions_options` treat an unresolvable set as the error it
/// is everywhere else.
fn resolve_import_deny_rules(
  cli_options: &CliOptions,
) -> Result<Option<Vec<String>>, AnyError> {
  Ok(cli_options.import_deny_permissions_options()?.deny_import)
}

#[allow(clippy::too_many_arguments, reason = "internal re-run plumbing")]
async fn autoinstall_package(
  req_ref: &JsrPackageReqReference,
  old_flags: &Flags,
  reload: bool,
  yes: bool,
  ende_dir: &Path,
  min_dep_age_config: &MinimumDependencyAgeConfig,
  import_deny_rules: Option<Vec<String>>,
) -> Result<CliFactory, AnyError> {
  fn make_new_flags(
    old_flags: &Flags,
    temp_dir: &Path,
    import_deny_rules: Option<Vec<String>>,
  ) -> Arc<Flags> {
    let mut new_flags = (*old_flags).clone();
    // The generated config below defines no permission sets, so the selection
    // is dropped in favour of the rules it resolved to.
    new_flags.permissions.deny_import = import_deny_rules;
    new_flags.permission_set = None;
    new_flags.config_flag = crate::args::ConfigFlag::Path(
      temp_dir
        .join(ende_config::ende_json::DEFAULT_CONFIG_FILE_NAME)
        .to_string_lossy()
        .into_owned(),
    );
    log::debug!("new_flags: {:?}", new_flags);

    Arc::new(new_flags)
  }
  let temp_dir = create_package_temp_dir(
    Some("jsr-"),
    req_ref.req(),
    reload,
    ende_dir,
    min_dep_age_config,
  )?;

  let new_flags = make_new_flags(old_flags, temp_dir.path(), import_deny_rules);
  let new_factory = CliFactory::from_flags(new_flags.clone());

  match temp_dir {
    XTempDir::Existing(_) => Ok(new_factory),

    XTempDir::New(temp_dir) => {
      // (Ende only.) Without a terminal to ask on, it refuses unless
      // `--yes` was given, as approving pins does. Upstream installed with
      // a warning, which `-q` hid.
      // `--no-prompt` and ENDE_NO_PROMPT turn the question off, as for pins.
      use std::io::IsTerminal;
      let answer = if yes {
        Some(Confirmation::Answer(true))
      } else if crate::args::resolve_no_prompt(&old_flags.permissions) {
        return Err(anyhow::anyhow!(
          "Installing {} needs approval, and --no-prompt (or ENDE_NO_PROMPT) turns the question off. Pass --yes to install it.",
          req_ref
        ));
      } else if std::io::stdin().is_terminal() {
        confirm_or_cancel(ConfirmOptions {
          default: true,
          message: format!("Install {}?", req_ref),
        })
      } else {
        None
      };
      let confirmed = match answer {
        Some(Confirmation::Answer(answer)) => answer,
        Some(Confirmation::Cancelled) => {
          #[allow(clippy::print_stderr, reason = "must show even with --quiet")]
          {
            eprintln!("Cancelled. {req_ref} was not installed.");
          }
          // 128 + SIGINT, as if the interrupt had not been caught.
          ende_runtime::exit(130);
        }
        None => {
          return Err(anyhow::anyhow!(
            "Ende can't ask whether to install {} (stdin and stderr aren't both a terminal). Pass --yes to install it.",
            req_ref
          ));
        }
      };
      if !confirmed {
        return Err(anyhow::anyhow!("Installation rejected"));
      }
      let ende_json =
        temp_dir.join(ende_config::ende_json::DEFAULT_CONFIG_FILE_NAME);
      let mut imports = serde_json::Map::new();
      imports.insert(
        req_ref.req().name.to_string(),
        serde_json::Value::String(format!("jsr:{}", req_ref.req())),
      );
      let mut ende_json_value = serde_json::json!({
        "imports": imports,
      });
      if let Some(min_dep_age) =
        minimum_dependency_age_config_json(min_dep_age_config)
      {
        ende_json_value
          .as_object_mut()
          .unwrap()
          .insert("minimumDependencyAge".to_string(), min_dep_age);
      }
      std::fs::write(&ende_json, serde_json::to_string(&ende_json_value)?)?;

      crate::tools::pm::cache_top_level_deps(
        &new_factory,
        None,
        CacheTopLevelDepsOptions {
          lockfile_only: false,
          additional_roots: vec![],
        },
      )
      .await?;

      if let Some(lockfile) = new_factory.maybe_lockfile().await? {
        lockfile.write_if_changed()?;
      }
      Ok(new_factory)
    }
  }
}

enum ReqRefOrUrl {
  Jsr(JsrPackageReqReference),
  Url(ende_core::url::Url),
}

#[cfg(all(test, unix))]
mod tests {
  use test_util::TempDir;

  use super::*;

  #[test]
  fn write_shim_builtin_name_is_symlink() {
    let temp_dir = TempDir::new();
    let dir = temp_dir.path().as_path();
    write_shim(dir, EndeXShimName::Endex).unwrap();
    let link = dir.join("endex");
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert_eq!(std::fs::read_link(link).unwrap(), Path::new("./ende"));
  }

  #[test]
  fn write_shim_other_name_is_script() {
    let temp_dir = TempDir::new();
    let dir = temp_dir.path().as_path();
    write_shim(dir, EndeXShimName::Other("denox".to_string())).unwrap();
    let shim = dir.join("denox");
    assert!(shim.symlink_metadata().unwrap().is_file());
    assert!(
      std::fs::read_to_string(shim)
        .unwrap()
        .contains("exec \"$SCRIPT_DIR/ende\" x \"$@\"")
    );
  }

  // (Ende only.) Installing an alias again replaces it.
  #[test]
  fn write_shim_twice_replaces_the_alias() {
    let temp_dir = TempDir::new();
    temp_dir.write("ende", "binary");
    let dir = temp_dir.path().as_path();
    for _ in 0..2 {
      write_shim(dir, EndeXShimName::Endex).unwrap();
      write_shim(dir, EndeXShimName::Other("denox".to_string())).unwrap();
    }
    assert_eq!(
      std::fs::read_link(dir.join("endex")).unwrap(),
      Path::new("./ende")
    );
    assert!(dir.join("denox").symlink_metadata().unwrap().is_file());
    assert_eq!(temp_dir.read_to_string("ende"), "binary");
  }

  // (Ende only.) A file that isn't an alias of this ende is left alone.
  #[test]
  fn write_shim_refuses_to_replace_another_file() {
    let temp_dir = TempDir::new();
    temp_dir.write("ende", "binary");
    temp_dir.write("endex", "mine");
    temp_dir.write("denox", "mine too");
    let dir = temp_dir.path().as_path();
    let err = write_shim(dir, EndeXShimName::Endex)
      .unwrap_err()
      .to_string();
    assert!(err.contains("isn't an `ende x` alias"), "{err}");
    let err = write_shim(dir, EndeXShimName::Other("denox".to_string()))
      .unwrap_err()
      .to_string();
    assert!(err.contains("isn't an `ende x` alias"), "{err}");
    assert_eq!(temp_dir.read_to_string("endex"), "mine");
    assert_eq!(temp_dir.read_to_string("denox"), "mine too");
  }

  /// A `denox` symlink installed when `denox` was a built-in name must be
  /// replaced, not written through (which would overwrite the binary).
  #[test]
  fn write_shim_script_replaces_existing_symlink() {
    let temp_dir = TempDir::new();
    temp_dir.write("ende", "binary");
    temp_dir.symlink_file("ende", "denox");
    let dir = temp_dir.path().as_path();
    write_shim(dir, EndeXShimName::Other("denox".to_string())).unwrap();
    assert_eq!(temp_dir.read_to_string("ende"), "binary");
    assert!(dir.join("denox").symlink_metadata().unwrap().is_file());
  }
}
