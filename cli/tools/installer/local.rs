// Copyright 2018-2026 the Deno authors. MIT license.

use std::sync::Arc;

use ende_core::anyhow::bail;
use ende_core::error::AnyError;
use ende_core::url::Url;

use super::print_install_report;
use crate::args::AddFlags;
use crate::args::CiFlags;
use crate::args::Flags;
use crate::args::InstallFlagsLocal;
use crate::args::InstallTopLevelFlags;
use crate::factory::CliFactory;

pub async fn install_local(
  flags: Arc<Flags>,
  install_flags: InstallFlagsLocal,
) -> Result<(), AnyError> {
  match install_flags {
    InstallFlagsLocal::Add(add_flags) => {
      crate::tools::pm::add(
        flags,
        add_flags,
        crate::tools::pm::AddCommandName::Install,
      )
      .await
    }
    InstallFlagsLocal::Entrypoints(entrypoints) => {
      super::install_from_entrypoints(flags, entrypoints).await
    }
    InstallFlagsLocal::TopLevel(top_level_flags) => {
      // (Ende only.) `false`: not `ende ci`.
      install_top_level(flags, top_level_flags, false).await
    }
  }
}

/// `ende install` with no packages or entry points, and `ende ci`.
async fn install_top_level(
  flags: Arc<Flags>,
  top_level_flags: InstallTopLevelFlags,
  // (Ende only.) Whether this is `ende ci`, which refuses `isolate` rules
  // the lockfile has no record of instead of naming them.
  ci: bool,
) -> Result<(), AnyError> {
  let start_instant = std::time::Instant::now();
  // (Ende only.) Whether the approvals below may ask: --yes, --no-prompt
  // and ENDE_NO_PROMPT.
  let approval = crate::pins::Approval::new(top_level_flags.yes, &flags);
  let factory = CliFactory::from_flags(flags);

  // the actual work
  crate::tools::pm::cache_top_level_deps(
    &factory,
    None,
    crate::tools::pm::CacheTopLevelDepsOptions {
      lockfile_only: top_level_flags.lockfile_only,
      additional_roots: vec![],
    },
  )
  .await?;

  // Pins the extensions ende.json declares, asking before it records a
  // changed source, manifest or grant.
  factory
    .extension_registry()
    .await?
    .approve_changes(approval)
    .await?;

  // Pins the `isolate` rules' grants, and asks before it records a changed
  // grant or a changed manifest of an entry the lockfile records.
  super::approve_sandbox_pins(&factory, None, approval).await?;

  if let Some(lockfile) = factory.maybe_lockfile().await? {
    lockfile.write_if_changed()?;
  }

  // (Ende only.)
  super::check_unrecorded_rules(&factory, ci).await?;

  let install_reporter = factory.install_reporter()?.unwrap().clone();
  print_install_report(start_instant.elapsed(), &install_reporter);

  Ok(())
}

pub async fn ci_command(
  flags: Arc<Flags>,
  _ci_flags: CiFlags,
) -> Result<(), AnyError> {
  let factory = CliFactory::from_flags(flags.clone());
  if factory.maybe_lockfile().await?.is_none() {
    // (Ende only.) Worded as for a config without one (see
    // `LockfileLock::error_if_changed`). There is none here because the
    // config turns it off (`ende ci` takes no --no-lock), or because there
    // is no config, without which `ende install` writes none either.
    if let Some(config) = factory.cli_options()?.workspace().root_ende_json() {
      let path = deno_path_util::url_to_file_path(&config.specifier)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| config.specifier.to_string());
      bail!(
        "\"lock\": false in {path} turns the lockfile off, and `ende ci` requires one. Remove it, run `ende install`, and commit what it writes."
      );
    }
    bail!(
      "ende.lock doesn't exist, and `ende ci` requires one, which Ende keeps only beside an ende.json. Add an ende.json, run `ende install`, and commit what it writes."
    );
  }
  drop(factory);
  install_top_level(
    flags,
    InstallTopLevelFlags {
      lockfile_only: false,
      yes: false,
    },
    // (Ende only.) `ende ci`.
    true,
  )
  .await
}

pub fn check_if_installs_a_single_package_globally(
  maybe_add_flags: Option<&AddFlags>,
) -> Result<(), AnyError> {
  let Some(add_flags) = maybe_add_flags else {
    return Ok(());
  };
  if add_flags.packages.len() != 1 {
    return Ok(());
  }
  let Ok(url) = Url::parse(&add_flags.packages[0]) else {
    return Ok(());
  };
  if matches!(url.scheme(), "http" | "https") {
    bail!(
      "Failed to install \"{}\" specifier. If you are trying to install {} globally, run again with `-g` flag:\n  ende install -g {}",
      url.scheme(),
      url.as_str(),
      url.as_str()
    );
  }
  Ok(())
}
