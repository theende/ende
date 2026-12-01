// Copyright 2026 the Ende authors. MIT license.

//! (Ende only.) The SHA-256 sums of the runtime archives
//! (`endert-<target>.zip`, `libendert-<target>.zip`) that `ende compile` and
//! `ende desktop` download from dl.ende.sh. The release workflow
//! (.github/workflows/release.ts) writes them to `runtime_sums.txt`: a
//! `# version: v<version>` line, then a `<sha256>  <archive>` line per
//! archive. It builds `ende` with `ENDE_RUNTIME_SUMS` pointing at that file,
//! and `cli/build.rs` checks it with [`validate`] and embeds it.
//!
//! This file is also compiled into `build.rs` (via `#[path]`), which is why it
//! only depends on `std`.

/// The targets every release builds the runtime archives for. A test checks
/// that these are the `--target` values `ende compile` accepts.
pub const RELEASE_TARGETS: &[&str] = &[
  "x86_64-unknown-linux-gnu",
  "aarch64-unknown-linux-gnu",
  "x86_64-pc-windows-msvc",
  "aarch64-apple-darwin",
];

/// The runtime archives a release publishes for each target, as
/// `<prefix>-<target>.zip`.
const ARCHIVE_PREFIXES: &[&str] = &["endert", "libendert"];

/// Checks the contents of a `runtime_sums.txt` for the release `version`
/// (without the `v`): it has one `# version: v<version>` line and no other
/// comment, every other non-blank line is a lowercase hex SHA-256, two spaces
/// and an archive name, and it lists both archives of every release target,
/// once, and nothing else.
#[cfg_attr(
  not(test),
  allow(dead_code, reason = "cli/build.rs runs it; ende only tests it")
)]
pub fn validate(contents: &str, version: &str) -> Result<(), String> {
  let mut found_version = None;
  let mut names = Vec::new();
  for (index, line) in contents.lines().enumerate() {
    let line_number = index + 1;
    if line.trim().is_empty() {
      continue;
    }
    if let Some(comment) = line.strip_prefix('#') {
      let Some(value) = comment.trim().strip_prefix("version:") else {
        return Err(format!(
          "line {line_number}: the only comment allowed is `# version:`, got {line:?}"
        ));
      };
      if found_version.is_some() {
        return Err(format!("line {line_number}: a second `# version:`"));
      }
      found_version = Some(value.trim());
      continue;
    }
    let Some((sum, name)) = line.split_once("  ") else {
      return Err(format!(
        "line {line_number}: expected `<sha256>  <archive>`, got {line:?}"
      ));
    };
    if sum.len() != 64
      || !sum.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
      return Err(format!(
        "line {line_number}: {sum:?} is not a lowercase hex SHA-256"
      ));
    }
    if names.contains(&name) {
      return Err(format!("line {line_number}: {name} is listed twice"));
    }
    names.push(name);
  }

  let expected_version = format!("v{version}");
  match found_version {
    None => return Err("no `# version:` line".to_string()),
    Some(found) if found != expected_version => {
      return Err(format!(
        "it is for {found}, but cli/lib/version.txt is {expected_version}"
      ));
    }
    Some(_) => {}
  }

  let expected_names = RELEASE_TARGETS
    .iter()
    .flat_map(|target| {
      ARCHIVE_PREFIXES
        .iter()
        .map(move |prefix| format!("{prefix}-{target}.zip"))
    })
    .collect::<Vec<_>>();
  if let Some(name) = names
    .iter()
    .find(|name| !expected_names.iter().any(|expected| expected == *name))
  {
    return Err(format!("{name} is not a runtime archive releases publish"));
  }
  if let Some(missing) = expected_names
    .iter()
    .find(|expected| !names.contains(&expected.as_str()))
  {
    return Err(format!("no sum for {missing}"));
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::RELEASE_TARGETS;
  use super::validate;

  const SUM: &str =
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

  fn manifest(version: &str) -> String {
    let mut manifest = format!("# version: v{version}\n");
    for target in RELEASE_TARGETS {
      manifest.push_str(&format!("{SUM}  endert-{target}.zip\n"));
      manifest.push_str(&format!("{SUM}  libendert-{target}.zip\n"));
    }
    manifest
  }

  #[test]
  fn release_targets_are_the_compile_targets() {
    let mut release_targets = RELEASE_TARGETS.to_vec();
    release_targets.sort();
    let mut compile_targets = ende_cli_parser::defs::SUPPORTED_OS.to_vec();
    compile_targets.sort();
    assert_eq!(release_targets, compile_targets);
  }

  #[test]
  fn accepts_a_complete_manifest() {
    assert_eq!(validate(&manifest("2026.11.10"), "2026.11.10"), Ok(()));
    let with_blank_lines = manifest("2026.11.10").replace('\n', "\n\n");
    assert_eq!(validate(&with_blank_lines, "2026.11.10"), Ok(()));
  }

  #[test]
  fn refuses_another_version() {
    assert_eq!(
      validate(&manifest("2026.11.9"), "2026.11.10"),
      Err(
        "it is for v2026.11.9, but cli/lib/version.txt is v2026.11.10"
          .to_string()
      )
    );
  }

  #[test]
  fn refuses_a_missing_or_second_version_line() {
    let without =
      manifest("2026.11.10").replace("# version: v2026.11.10\n", "");
    assert_eq!(
      validate(&without, "2026.11.10"),
      Err("no `# version:` line".to_string())
    );
    let twice = format!("# version: v2026.11.10\n{}", manifest("2026.11.10"));
    assert_eq!(
      validate(&twice, "2026.11.10"),
      Err("line 2: a second `# version:`".to_string())
    );
  }

  #[test]
  fn refuses_a_sum_that_is_not_64_lowercase_hex_characters() {
    for bad in [&SUM[1..], &SUM.to_uppercase(), &SUM.replace('a', "g")] {
      let contents = manifest("2026.11.10").replacen(SUM, bad, 1);
      assert_eq!(
        validate(&contents, "2026.11.10"),
        Err(format!("line 2: {bad:?} is not a lowercase hex SHA-256")),
      );
    }
  }

  #[test]
  fn refuses_a_comment_other_than_the_version() {
    let contents = format!("{}# built on a Tuesday\n", manifest("2026.11.10"));
    assert_eq!(
      validate(&contents, "2026.11.10"),
      Err(
        "line 10: the only comment allowed is `# version:`, got \"# built on a Tuesday\""
          .to_string()
      ),
    );
  }

  #[test]
  fn refuses_a_line_without_a_name() {
    let contents = format!("{}{SUM}\n", manifest("2026.11.10"));
    assert_eq!(
      validate(&contents, "2026.11.10"),
      Err(format!(
        "line 10: expected `<sha256>  <archive>`, got {SUM:?}"
      )),
    );
  }

  #[test]
  fn refuses_a_missing_archive() {
    let contents = manifest("2026.11.10")
      .replace(&format!("{SUM}  libendert-aarch64-apple-darwin.zip\n"), "");
    assert_eq!(
      validate(&contents, "2026.11.10"),
      Err("no sum for libendert-aarch64-apple-darwin.zip".to_string())
    );
  }

  #[test]
  fn refuses_an_archive_listed_twice_or_unknown() {
    let twice = format!(
      "{}{SUM}  endert-aarch64-apple-darwin.zip\n",
      manifest("2026.11.10")
    );
    assert_eq!(
      validate(&twice, "2026.11.10"),
      Err(
        "line 10: endert-aarch64-apple-darwin.zip is listed twice".to_string()
      )
    );
    let quickjs = format!(
      "{}{SUM}  endert-quickjs-aarch64-apple-darwin.zip\n",
      manifest("2026.11.10")
    );
    assert_eq!(
      validate(&quickjs, "2026.11.10"),
      Err(
        "endert-quickjs-aarch64-apple-darwin.zip is not a runtime archive \
         releases publish"
          .to_string()
      )
    );
  }
}
