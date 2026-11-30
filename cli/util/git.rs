// Copyright 2018-2026 the Deno authors. MIT license.

use std::path::Path;
use std::process::Stdio;

use ende_core::anyhow::anyhow;
use ende_core::error::AnyError;
use tokio::process::Command;

/// (Ende only.) Git configuration passed in the environment
/// (`GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>`, `GIT_CONFIG_VALUE_<n>`,
/// `GIT_CONFIG_PARAMETERS`) is left out of the git Ende runs: it can name a
/// command for git to run. Env files can't set it anyway (see
/// `NOT_FROM_ENV_FILES` in cli/util/env.rs); this keeps it from any other
/// source too.
fn git_env_to_remove() -> Vec<std::ffi::OsString> {
  std::env::vars_os()
    .map(|(key, _)| key)
    .filter(|key| {
      key
        .to_str()
        .is_some_and(|key| key.to_ascii_uppercase().starts_with("GIT_CONFIG_"))
    })
    .collect()
}

/// (Ende only.) Arguments that go before the git subcommand, so that git
/// runs no command a repository's own configuration names (which a
/// downloaded or unpacked project could set): `core.fsmonitor`, and the
/// clean, smudge and process commands of the filters defined in the
/// repository's config (`git status` runs a clean filter on files whose
/// timestamps changed). The filters of the user's own config (git-lfs, say)
/// stay on, so the answer is the same as the user's `git status`.
///
/// Turning the filters off was chosen over a check that doesn't refresh the
/// index: without the refresh, a touched but unchanged file reads as
/// changed, and the clean filter is what tells them apart.
fn git_safe_args(cwd: &Path) -> Vec<String> {
  let mut args = vec!["-c".to_string(), "core.fsmonitor=false".to_string()];
  for name in repository_filter_names(cwd) {
    for setting in ["clean=", "smudge=", "process=", "required=false"] {
      args.push("-c".to_string());
      args.push(format!("filter.{name}.{setting}"));
    }
  }
  args
}

/// The filters defined in the repository's own config (`local` and
/// `worktree` scopes, includes followed). `git config` itself runs nothing.
/// Without `--show-scope` (git before 2.26), every filter is listed.
fn repository_filter_names(cwd: &Path) -> Vec<String> {
  let run = |args: &[&str]| {
    let mut command = std::process::Command::new("git");
    for key in git_env_to_remove() {
      command.env_remove(key);
    }
    command
      .current_dir(cwd)
      .args(["-c", "core.fsmonitor=false", "config"])
      .args(args)
      .stderr(Stdio::null())
      .output()
      .ok()
  };
  let (output, scoped) =
    match run(&["--show-scope", "--get-regexp", r"^filter\."]) {
      // 1 is "no such keys"; anything else may be an old git.
      Some(output)
        if output.status.success() || output.status.code() == Some(1) =>
      {
        (output, true)
      }
      _ => match run(&["--get-regexp", r"^filter\."]) {
        Some(output) => (output, false),
        None => return Vec::new(),
      },
    };
  let mut names = Vec::new();
  for line in String::from_utf8_lossy(&output.stdout).lines() {
    let mut words = line.split_whitespace();
    let key = if scoped {
      let scope = words.next().unwrap_or_default();
      if scope != "local" && scope != "worktree" {
        continue;
      }
      words.next()
    } else {
      words.next()
    };
    // `filter.<name>.<setting>`; a name may contain dots.
    let Some(rest) = key.and_then(|key| key.strip_prefix("filter.")) else {
      continue;
    };
    let Some((name, _)) = rest.rsplit_once('.') else {
      continue;
    };
    if !names.iter().any(|n| n == name) {
      names.push(name.to_string());
    }
  }
  names
}

/// Run `git` with `args` in `cwd`, returning stdout on success.
pub fn run_git(cwd: &Path, args: &[&str]) -> Result<String, AnyError> {
  let mut command = std::process::Command::new("git");
  for key in git_env_to_remove() {
    command.env_remove(key);
  }
  let output = match command
    .current_dir(cwd)
    .args(git_safe_args(cwd))
    .args(args)
    .output()
  {
    Ok(output) => output,
    Err(err) => {
      return Err(anyhow!(
        "Failed to run `git {}`: {err}. Is git installed and on PATH?",
        args.join(" ")
      ));
    }
  };
  if !output.status.success() {
    return Err(anyhow!(
      "`git {}` failed: {}",
      args.join(" "),
      String::from_utf8_lossy(&output.stderr).trim()
    ));
  }
  Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn check_if_git_repo_dirty(cwd: &Path) -> Option<String> {
  let bin_name = if cfg!(windows) { "git.exe" } else { "git" };

  //  Check if git exists
  let git_exists = Command::new(bin_name)
    .arg("--version")
    .stderr(Stdio::null())
    .stdout(Stdio::null())
    .status()
    .await
    .is_ok_and(|status| status.success());

  if !git_exists {
    return None; // Git is not installed
  }

  // Check if there are uncommitted changes. If git fails (killed,
  // permissions, repo missing), treat it the same as "git not installed":
  // we just don't have a working-tree signal, so don't block the user.
  let mut command = Command::new(bin_name);
  for key in git_env_to_remove() {
    command.env_remove(key);
  }
  let Ok(output) = command
    .current_dir(cwd)
    .args(git_safe_args(cwd))
    .args(["status", "--porcelain"])
    .output()
    .await
  else {
    return None;
  };

  if !output.status.success() {
    return None;
  }

  let output_str = String::from_utf8_lossy(&output.stdout);
  let text = output_str.trim();
  if text.is_empty() {
    None
  } else {
    Some(text.to_string())
  }
}
