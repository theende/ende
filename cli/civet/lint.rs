// Copyright 2018-2026 the Ende authors. MIT license.

//! Runs Civet's own linter (`civetlint`, from `eslint-plugin-civet`) over
//! `.civet` files. Ende does not reimplement ESLint; it only adapts the JSON
//! report and the exit status.

use std::path::Path;
use std::path::PathBuf;

use deno_terminal::colors;
use ende_core::anyhow::anyhow;
use ende_core::error::AnyError;
use ende_core::serde::Deserialize;
use ende_core::serde::Serialize;
use ende_core::serde_json;
use ende_print::drop_println;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
  file_path: String,
  messages: Vec<Message>,
  error_count: u32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Message {
  #[serde(default)]
  rule_id: Option<String>,
  severity: u8,
  message: String,
  #[serde(default)]
  line: Option<u32>,
  #[serde(default)]
  column: Option<u32>,
}

/// Lints `paths` with `civetlint`. Returns whether any error-severity
/// diagnostic was reported.
pub async fn lint(
  paths: &[PathBuf],
  fix: bool,
  json: bool,
  cwd: &Path,
) -> Result<bool, AnyError> {
  let paths = paths
    .iter()
    .map(|path| {
      if path.is_absolute() {
        path.clone()
      } else {
        cwd.join(path)
      }
    })
    .collect::<Vec<_>>();
  let cwd = common_ancestor(&paths, cwd);
  let linter = find_civetlint(&cwd).ok_or_else(|| {
    anyhow!(
      "Civet lint needs `civetlint` from `eslint-plugin-civet`. Install it, or point ENDE_CIVET_LINT at the binary."
    )
  })?;
  let linter = crate::util::fs::canonicalize_path(&linter).unwrap_or(linter);
  let mut command = if matches!(
    linter.extension().and_then(|ext| ext.to_str()),
    Some("js" | "mjs" | "cjs")
  ) {
    let mut command = tokio::process::Command::new(js_runtime());
    command.arg(&linter);
    command
  } else {
    tokio::process::Command::new(&linter)
  };
  command
    .arg("--format")
    .arg("json")
    .args(if fix { vec!["--fix"] } else { vec![] })
    .args(&paths)
    .current_dir(cwd);
  let output = command
    .output()
    .await
    .map_err(|err| anyhow!("Failed to run civetlint: {err}"))?;

  let reports: Vec<Report> =
    serde_json::from_slice(&output.stdout).map_err(|err| {
      let stderr = String::from_utf8_lossy(&output.stderr);
      anyhow!(
        "civetlint did not return an ESLint JSON report: {err}{}",
        if stderr.trim().is_empty() {
          String::new()
        } else {
          format!("\n{stderr}")
        }
      )
    })?;

  if json {
    drop_println!("{}", serde_json::to_string_pretty(&reports)?);
  } else {
    for report in &reports {
      for message in &report.messages {
        let label = if message.severity >= 2 {
          colors::red("error").to_string()
        } else {
          colors::yellow("warning").to_string()
        };
        let rule = message.rule_id.as_deref().unwrap_or("civet");
        drop_println!("{}[{}]: {}", label, colors::bold(rule), message.message);
        if let Some(line) = message.line {
          drop_println!(
            "  --> {}:{}:{}",
            colors::cyan(&report.file_path),
            line,
            message.column.unwrap_or(1)
          );
        }
      }
    }
  }

  Ok(reports.iter().any(|report| report.error_count > 0))
}

fn common_ancestor(paths: &[PathBuf], fallback: &Path) -> PathBuf {
  let mut parents = paths.iter().filter_map(|path| path.parent());
  let Some(first) = parents.next() else {
    return fallback.to_path_buf();
  };
  let mut common = first.to_path_buf();
  for parent in parents {
    while !parent.starts_with(&common) {
      if !common.pop() {
        return fallback.to_path_buf();
      }
    }
  }
  if common.as_os_str().is_empty() {
    fallback.to_path_buf()
  } else {
    common
  }
}

fn js_runtime() -> &'static str {
  let has = |name: &str| {
    std::env::var_os("PATH").is_some_and(|paths| {
      std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
    })
  };
  if has("node") { "node" } else { "bun" }
}

fn find_civetlint(start: &Path) -> Option<PathBuf> {
  if let Some(configured) = std::env::var_os("ENDE_CIVET_LINT") {
    let configured = PathBuf::from(configured);
    if configured.is_file() {
      return Some(configured);
    }
  }

  let mut dir = Some(start);
  while let Some(current) = dir {
    for name in ["civetlint", "civetlint.cmd"] {
      let candidate = current.join("node_modules").join(".bin").join(name);
      if candidate.is_file() {
        return Some(candidate);
      }
    }
    dir = current.parent();
  }

  if let Some(paths) = std::env::var_os("PATH") {
    for directory in std::env::split_paths(&paths) {
      for name in ["civetlint", "civetlint.cmd"] {
        let candidate = directory.join(name);
        if candidate.is_file() {
          return Some(candidate);
        }
      }
    }
  }

  None
}
