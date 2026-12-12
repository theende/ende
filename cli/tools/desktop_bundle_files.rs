// Copyright 2018-2026 the Ende authors. MIT license.

//! (Ende only.) `desktop.resources` and `desktop.sidecars` in ende.json: the
//! files a desktop app ships with, resolved for a target and checked before
//! `ende desktop` fetches anything.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;

use deno_path_util::normalize_path;
use ende_config::ende_json::DesktopConfig;
use ende_config::ende_json::DesktopResourceConfig;
use ende_config::glob::FileCollector;
use ende_config::glob::FilePatterns;
use ende_config::glob::PathOrPattern;
use ende_config::glob::PathOrPatternSet;
use ende_config::glob::is_glob_pattern;
use ende_core::anyhow::Context;
use ende_core::anyhow::bail;
use ende_core::error::AnyError;

use crate::sys::CliSys;

/// The files `desktop.resources` and `desktop.sidecars` put in an app for a
/// target.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[allow(dead_code, reason = "the bundle staging reads these")]
pub struct BundleFiles {
  /// Sorted by destination.
  pub resources: Vec<BundleResource>,
  /// In the config's order.
  pub sidecars: Vec<BundleSidecar>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code, reason = "the bundle staging reads these")]
pub struct BundleResource {
  /// The file to copy, absolute. A symlink is copied as its target's contents.
  pub source: PathBuf,
  /// Where it goes, relative to the app's resources.
  pub destination: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code, reason = "the bundle staging reads these")]
pub struct BundleSidecar {
  pub name: String,
  /// The executable for the target, absolute.
  pub source: PathBuf,
  /// Its file name in the app: `<name>`, or `<name>.exe` for a Windows
  /// target.
  pub file_name: String,
}

/// Resolves `desktop.resources` and `desktop.sidecars` for `target_triple`,
/// and errors on an entry that can't be bundled: a sidecar name that isn't
/// a plain file name or differs from another only in case, a sidecar
/// without a file for the target, a destination that is absolute, has `..`
/// or is used twice (case-insensitively, as on macOS and Windows), a glob
/// that matches nothing, or a symlink to a directory.
pub fn resolve_bundle_files(
  config: &DesktopConfig,
  target_triple: &str,
) -> Result<BundleFiles, AnyError> {
  let mut resources = Vec::new();
  for entry in config.resources.iter().flatten() {
    resources.extend(resolve_resource(entry)?);
  }
  let resources = check_destinations(resources)?;

  let mut sidecars = Vec::new();
  let mut names = HashMap::new();
  for (name, sidecar) in config.sidecars.iter().flatten() {
    let valid = !name.starts_with('.')
      && !name.is_empty()
      && name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !valid {
      bail!(
        "\"desktop.sidecars\" name \"{name}\" is invalid: use letters, digits, \
         \".\", \"_\" and \"-\", not starting with \".\""
      );
    }
    if let Some(other) = names.insert(name.to_lowercase(), name) {
      bail!(
        "\"desktop.sidecars\" has both \"{other}\" and \"{name}\": sidecar names \
         must differ in more than case"
      );
    }
    let windows = target_triple.contains("windows");
    let source = match sidecar.targets.get(target_triple) {
      Some(source) => {
        if !source.exists() {
          bail!(
            "sidecar \"{name}\": \"desktop.sidecars.{name}.targets\" names {} \
             for {target_triple}, which doesn't exist",
            source.display()
          );
        }
        source.clone()
      }
      None => {
        let mut source = sidecar.path.clone().into_os_string();
        source.push(format!("-{target_triple}"));
        if windows {
          source.push(".exe");
        }
        let source = PathBuf::from(source);
        if !source.exists() {
          bail!(
            "sidecar \"{name}\" has no file for {target_triple}: expected {}. \
             Add it, or set \"desktop.sidecars.{name}.targets\" for \
             \"{target_triple}\" to the file to use",
            source.display()
          );
        }
        source
      }
    };
    if !source.is_file() {
      bail!("sidecar \"{name}\": {} isn't a file", source.display());
    }
    sidecars.push(BundleSidecar {
      name: name.clone(),
      source,
      file_name: if windows {
        format!("{name}.exe")
      } else {
        name.clone()
      },
    });
  }

  Ok(BundleFiles {
    resources,
    sidecars,
  })
}

/// The files a `desktop.resources` entry copies, and where to.
fn resolve_resource(
  entry: &DesktopResourceConfig,
) -> Result<Vec<BundleResource>, AnyError> {
  match entry {
    DesktopResourceConfig::Glob { base, pattern } => {
      let describe = || format!("\"desktop.resources\" entry \"{pattern}\"");
      if is_absolute(pattern) {
        bail!(
          "{} must be relative to the config file's directory",
          describe()
        );
      }
      if pattern.split(['/', '\\']).any(|part| part == "..") {
        bail!(
          "{} goes outside the config file's directory; copy it with \
           {{ \"from\": ..., \"to\": ... }} instead",
          describe()
        );
      }
      let base = normalize_path(Cow::Borrowed(base));
      let include = PathOrPatternSet::from_include_relative_path_or_patterns(
        &base,
        std::slice::from_ref(pattern),
      )
      .with_context(describe)?;
      if !is_glob_pattern(pattern) {
        check_not_directory_symlink(&base.join(pattern))
          .with_context(describe)?;
      }
      let files = collect_files(&base, include).with_context(describe)?;
      if files.is_empty() {
        bail!("{} matched no files", describe());
      }
      files
        .into_iter()
        .map(|source| {
          let Ok(destination) = source.strip_prefix(&base) else {
            bail!(
              "{} matched {}, which is outside the config file's directory; \
               copy it with {{ \"from\": ..., \"to\": ... }} instead",
              describe(),
              source.display()
            );
          };
          Ok(BundleResource {
            destination: destination.to_path_buf(),
            source,
          })
        })
        .collect()
    }
    DesktopResourceConfig::Copy { from, to } => {
      let describe = || {
        format!(
          "\"desktop.resources\" entry {{ \"from\": \"{}\", \"to\": \"{to}\" }}",
          from.display()
        )
      };
      let to_path = parse_destination(to)
        .map_err(|why| ende_core::anyhow::anyhow!("{}: {why}", describe()))?;
      if std::fs::symlink_metadata(from).is_err() {
        bail!("{}: {} doesn't exist", describe(), from.display());
      }
      check_not_directory_symlink(from).with_context(describe)?;
      if !from.is_dir() {
        // A `to` that is empty or ends in a separator names a directory, as
        // with `cp`: the file keeps its name inside it.
        let destination =
          if to_path.as_os_str().is_empty() || to.ends_with(['/', '\\']) {
            match from.file_name() {
              Some(name) => to_path.join(name),
              None => bail!("{}: {} names no file", describe(), from.display()),
            }
          } else {
            to_path
          };
        return Ok(vec![BundleResource {
          source: from.clone(),
          destination,
        }]);
      }
      let from = normalize_path(Cow::Borrowed(from));
      let include =
        PathOrPatternSet::new(vec![PathOrPattern::Path(from.to_path_buf())]);
      let files = collect_files(&from, include).with_context(describe)?;
      if files.is_empty() {
        bail!("{}: {} has no files", describe(), from.display());
      }
      Ok(
        files
          .into_iter()
          .map(|source| BundleResource {
            // The collector only returns paths under `from`.
            destination: to_path.join(source.strip_prefix(&from).unwrap()),
            source,
          })
          .collect(),
      )
    }
  }
}

/// The files `include` matches under `base`, erroring on a symlink to a
/// directory (the walk doesn't follow symlinks, so it returns them as files).
fn collect_files(
  base: &Path,
  include: PathOrPatternSet,
) -> Result<Vec<PathBuf>, AnyError> {
  let patterns = FilePatterns {
    base: base.to_path_buf(),
    include: Some(include),
    exclude: Default::default(),
  };
  let files = FileCollector::new(|_| true)
    .collect_file_patterns(&CliSys::default(), &patterns);
  for file in &files {
    check_not_directory_symlink(file)?;
  }
  Ok(files)
}

/// A symlink to a file is copied as the file; one to a directory isn't
/// copied, so the bundle doesn't take in a tree the config doesn't name.
fn check_not_directory_symlink(path: &Path) -> Result<(), AnyError> {
  let Ok(metadata) = std::fs::symlink_metadata(path) else {
    // Doesn't exist: the caller says so.
    return Ok(());
  };
  if !metadata.is_symlink() {
    return Ok(());
  }
  match std::fs::metadata(path) {
    Ok(target) if target.is_dir() => bail!(
      "{} is a symlink to a directory; name the directory itself instead",
      path.display()
    ),
    Ok(_) => Ok(()),
    Err(err) => bail!("{} is a broken symlink: {err}", path.display()),
  }
}

fn is_absolute(path: &str) -> bool {
  let bytes = path.as_bytes();
  path.starts_with(['/', '\\'])
    || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

/// `to` as a relative path, `/` and `\` both separating components, so a
/// config means the same on every host.
fn parse_destination(to: &str) -> Result<PathBuf, String> {
  if is_absolute(to) {
    return Err(format!("\"to\" must be relative, got \"{to}\""));
  }
  let mut path = PathBuf::new();
  for part in to.split(['/', '\\']) {
    match part {
      "" | "." => {}
      ".." => {
        return Err(format!("\"to\" can't contain \"..\", got \"{to}\""));
      }
      part => path.push(part),
    }
  }
  Ok(path)
}

/// `destination` as ende.json writes it: `/`-separated on every host.
fn destination_display(destination: &Path) -> String {
  destination
    .components()
    .map(|c| c.as_os_str().to_string_lossy())
    .collect::<Vec<_>>()
    .join("/")
}

/// [`destination_display`], lowercased: macOS and Windows file systems ignore
/// case.
fn destination_key(destination: &Path) -> String {
  destination_display(destination).to_lowercase()
}

/// Sorts `resources` by destination, drops entries that copy the same file to
/// the same place twice, and errors when two files share a destination, or
/// one is put inside another.
fn check_destinations(
  mut resources: Vec<BundleResource>,
) -> Result<Vec<BundleResource>, AnyError> {
  resources.sort_by_cached_key(|r| destination_key(&r.destination));
  resources.dedup();
  let mut by_key = HashMap::new();
  for resource in &resources {
    let key = destination_key(&resource.destination);
    if let Some(other) = by_key.insert(key, resource) {
      bail!(
        "\"desktop.resources\" copies two files to \"{}\" (destinations ignore \
         case): {} and {}",
        destination_display(&resource.destination),
        other.source.display(),
        resource.source.display()
      );
    }
  }
  for resource in &resources {
    for parent in resource.destination.ancestors().skip(1) {
      if let Some(file) = by_key.get(&destination_key(parent)) {
        bail!(
          "\"desktop.resources\" copies {} to \"{}\", but also {} to \"{}\" \
           inside it",
          file.source.display(),
          destination_display(&file.destination),
          resource.source.display(),
          destination_display(&resource.destination)
        );
      }
    }
  }
  Ok(resources)
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;
  use std::path::Path;

  use ende_config::ende_json::DesktopResourceConfig;
  use ende_config::ende_json::DesktopSidecarConfig;

  use super::*;

  const MAC: &str = "aarch64-apple-darwin";
  const WINDOWS: &str = "x86_64-pc-windows-msvc";

  fn write(dir: &Path, path: &str) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x").unwrap();
  }

  fn glob(base: &Path, pattern: &str) -> DesktopResourceConfig {
    DesktopResourceConfig::Glob {
      base: base.to_path_buf(),
      pattern: pattern.to_string(),
    }
  }

  fn copy(base: &Path, from: &str, to: &str) -> DesktopResourceConfig {
    DesktopResourceConfig::Copy {
      from: base.join(from),
      to: to.to_string(),
    }
  }

  fn resources(
    resources: Vec<DesktopResourceConfig>,
  ) -> Result<Vec<(String, PathBuf)>, String> {
    let config = DesktopConfig {
      resources: Some(resources),
      ..Default::default()
    };
    let files =
      resolve_bundle_files(&config, MAC).map_err(|err| format!("{err:#}"))?;
    Ok(
      files
        .resources
        .into_iter()
        .map(|r| (destination_display(&r.destination), r.source))
        .collect(),
    )
  }

  fn sidecars(
    sidecars: Vec<(&str, DesktopSidecarConfig)>,
    target: &str,
  ) -> Result<Vec<BundleSidecar>, String> {
    let config = DesktopConfig {
      sidecars: Some(
        sidecars
          .into_iter()
          .map(|(name, sidecar)| (name.to_string(), sidecar))
          .collect(),
      ),
      ..Default::default()
    };
    resolve_bundle_files(&config, target)
      .map(|files| files.sidecars)
      .map_err(|err| format!("{err:#}"))
  }

  fn sidecar(base: &Path, path: &str) -> DesktopSidecarConfig {
    DesktopSidecarConfig {
      path: base.join(path),
      targets: BTreeMap::new(),
    }
  }

  #[test]
  fn nothing_configured() {
    assert_eq!(
      resolve_bundle_files(&DesktopConfig::default(), MAC).unwrap(),
      BundleFiles::default()
    );
  }

  #[test]
  fn glob_files_keep_their_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "assets/a.png");
    write(dir, "assets/sub/b.png");
    write(dir, "assets/c.txt");
    write(dir, "notes.md");

    assert_eq!(
      resources(vec![glob(dir, "assets/**/*.png"), glob(dir, "notes.md")])
        .unwrap(),
      vec![
        ("assets/a.png".to_string(), dir.join("assets/a.png")),
        ("assets/sub/b.png".to_string(), dir.join("assets/sub/b.png")),
        ("notes.md".to_string(), dir.join("notes.md")),
      ]
    );
    // A directory path takes the files in it, which keep their path too.
    assert_eq!(
      resources(vec![glob(dir, "assets/sub")]).unwrap(),
      vec![("assets/sub/b.png".to_string(), dir.join("assets/sub/b.png"))]
    );
    // Overlapping entries that copy a file to the same place are fine.
    assert_eq!(
      resources(vec![glob(dir, "assets/*.png"), glob(dir, "assets/a.png")])
        .unwrap()
        .len(),
      1
    );
  }

  #[test]
  fn glob_matching_nothing_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "assets/a.png");

    for pattern in ["assets/*.jpg", "asets/**/*.png", "missing.txt"] {
      let message = resources(vec![glob(dir, pattern)]).unwrap_err();
      assert!(
        message.contains(&format!(
          r#""desktop.resources" entry "{pattern}" matched no files"#
        )),
        "{message}"
      );
    }
  }

  #[test]
  fn globs_must_stay_in_the_config_directory() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "app/a.png");
    write(dir.path(), "shared/b.png");
    let app = dir.path().join("app");

    let message = resources(vec![glob(&app, "../shared/*.png")]).unwrap_err();
    assert!(
      message.contains(r#""desktop.resources" entry "../shared/*.png""#)
        && message.contains("outside the config file's directory")
        && message.contains(r#""from""#),
      "{message}"
    );
    let absolute = dir.path().join("shared/*.png");
    let absolute = absolute.to_string_lossy();
    let message = resources(vec![glob(&app, &absolute)]).unwrap_err();
    assert!(message.contains("must be relative"), "{message}");
  }

  #[test]
  fn copy_a_file_or_directory() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "data/x.json");
    write(dir, "data/n/y.json");
    write(dir, "readme.txt");

    assert_eq!(
      resources(vec![
        copy(dir, "data/", "out/"),
        copy(dir, "readme.txt", "./docs\\README"),
        copy(dir, "data/n", ""),
        copy(dir, "readme.txt", "notes/"),
        copy(dir, "data/x.json", "."),
      ])
      .unwrap(),
      vec![
        ("docs/README".to_string(), dir.join("readme.txt")),
        ("notes/readme.txt".to_string(), dir.join("readme.txt")),
        ("out/n/y.json".to_string(), dir.join("data/n/y.json")),
        ("out/x.json".to_string(), dir.join("data/x.json")),
        ("x.json".to_string(), dir.join("data/x.json")),
        ("y.json".to_string(), dir.join("data/n/y.json")),
      ]
    );
  }

  #[test]
  fn copy_errors() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "a.txt");
    std::fs::create_dir(dir.join("empty")).unwrap();

    for (from, to, why) in [
      (
        "a.txt",
        "/etc/a.txt",
        r#""to" must be relative, got "/etc/a.txt""#,
      ),
      ("a.txt", "\\a.txt", r#""to" must be relative"#),
      ("a.txt", "C:/a.txt", r#""to" must be relative"#),
      (
        "a.txt",
        "../a.txt",
        r#""to" can't contain "..", got "../a.txt""#,
      ),
      ("a.txt", "docs/../../a.txt", r#""to" can't contain "..""#),
      ("a.txt", "docs\\..\\a.txt", r#""to" can't contain "..""#),
      ("missing.txt", "a.txt", "doesn't exist"),
      ("empty", "empty", "has no files"),
    ] {
      let message = resources(vec![copy(dir, from, to)]).unwrap_err();
      assert!(
        message.contains(r#""desktop.resources" entry { "from": "#)
          && message.contains(why),
        "{from} -> {to}: {message}"
      );
    }
  }

  #[test]
  fn destinations_are_unique_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "assets/Logo.png");
    write(dir, "other.png");
    write(dir, "docs.txt");

    let message = resources(vec![
      glob(dir, "assets/*.png"),
      copy(dir, "other.png", "assets/logo.png"),
    ])
    .unwrap_err();
    assert!(
      message.contains("copies two files to")
        && message.contains("Logo.png")
        && message.contains("other.png"),
      "{message}"
    );

    // A file can't also be a directory.
    let message = resources(vec![
      copy(dir, "docs.txt", "assets"),
      glob(dir, "assets/*.png"),
    ])
    .unwrap_err();
    assert!(
      message.contains(r#"to "assets""#)
        && message.contains(r#""assets/Logo.png" inside it"#),
      "{message}"
    );
  }

  #[cfg(unix)]
  #[test]
  fn symlinks() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "real/a.txt");
    write(dir, "data/b.txt");
    symlink(dir.join("real/a.txt"), dir.join("data/link.txt")).unwrap();

    // A symlink to a file is copied as the file.
    assert_eq!(
      resources(vec![copy(dir, "data", "data")]).unwrap(),
      vec![
        ("data/b.txt".to_string(), dir.join("data/b.txt")),
        ("data/link.txt".to_string(), dir.join("data/link.txt")),
      ]
    );
    assert_eq!(resources(vec![glob(dir, "data/*.txt")]).unwrap().len(), 2);

    // A symlink to a directory is refused, wherever it's found.
    symlink(dir.join("real"), dir.join("data/real")).unwrap();
    symlink(dir.join("real"), dir.join("linked")).unwrap();
    for entry in [
      copy(dir, "data", "data"),
      copy(dir, "linked", "linked"),
      glob(dir, "data/*"),
      glob(dir, "linked"),
    ] {
      let message = resources(vec![entry.clone()]).unwrap_err();
      assert!(
        message.contains("is a symlink to a directory"),
        "{entry:?}: {message}"
      );
    }

    // So is a broken one.
    std::fs::remove_file(dir.join("data/real")).unwrap();
    symlink(dir.join("gone"), dir.join("data/broken")).unwrap();
    let message = resources(vec![copy(dir, "data", "data")]).unwrap_err();
    assert!(message.contains("broken"), "{message}");
  }

  #[test]
  fn sidecar_file_is_named_after_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "bin/ffmpeg-aarch64-apple-darwin");
    write(dir, "bin/ffmpeg-x86_64-pc-windows-msvc.exe");

    assert_eq!(
      sidecars(vec![("ffmpeg", sidecar(dir, "bin/ffmpeg"))], MAC).unwrap(),
      vec![BundleSidecar {
        name: "ffmpeg".to_string(),
        source: dir.join("bin/ffmpeg-aarch64-apple-darwin"),
        file_name: "ffmpeg".to_string(),
      }]
    );
    assert_eq!(
      sidecars(vec![("ffmpeg", sidecar(dir, "bin/ffmpeg"))], WINDOWS).unwrap(),
      vec![BundleSidecar {
        name: "ffmpeg".to_string(),
        source: dir.join("bin/ffmpeg-x86_64-pc-windows-msvc.exe"),
        file_name: "ffmpeg.exe".to_string(),
      }]
    );
  }

  #[test]
  fn sidecar_target_override() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "vendor/ffmpeg.exe");
    let mut ffmpeg = sidecar(dir, "bin/ffmpeg");
    ffmpeg
      .targets
      .insert(WINDOWS.to_string(), dir.join("vendor/ffmpeg.exe"));
    ffmpeg
      .targets
      .insert(MAC.to_string(), dir.join("vendor/missing"));

    assert_eq!(
      sidecars(vec![("ffmpeg", ffmpeg.clone())], WINDOWS).unwrap()[0].source,
      dir.join("vendor/ffmpeg.exe")
    );
    let message = sidecars(vec![("ffmpeg", ffmpeg)], MAC).unwrap_err();
    assert!(
      message.contains(r#""desktop.sidecars.ffmpeg.targets""#)
        && message.contains(&dir.join("vendor/missing").display().to_string())
        && message.contains("doesn't exist"),
      "{message}"
    );
  }

  #[test]
  fn sidecar_missing_for_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "bin/ffmpeg-aarch64-apple-darwin");

    let message =
      sidecars(vec![("ffmpeg", sidecar(dir, "bin/ffmpeg"))], WINDOWS)
        .unwrap_err();
    let expected = dir.join("bin/ffmpeg-x86_64-pc-windows-msvc.exe");
    assert!(
      message
        .contains(r#"sidecar "ffmpeg" has no file for x86_64-pc-windows-msvc"#)
        && message.contains(&expected.display().to_string())
        && message.contains(r#""desktop.sidecars.ffmpeg.targets""#),
      "{message}"
    );

    // A directory isn't an executable.
    std::fs::create_dir_all(dir.join("bin/tool-aarch64-apple-darwin")).unwrap();
    let message =
      sidecars(vec![("tool", sidecar(dir, "bin/tool"))], MAC).unwrap_err();
    assert!(message.contains("isn't a file"), "{message}");
  }

  #[test]
  fn sidecar_names() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for name in ["ffmpeg", "FFmpeg", "a.b_c-1"] {
      write(dir, &format!("bin/{name}-aarch64-apple-darwin"));
    }

    assert_eq!(
      sidecars(vec![("a.b_c-1", sidecar(dir, "bin/a.b_c-1"))], MAC)
        .unwrap()
        .len(),
      1
    );
    for name in ["", ".hidden", "a/b", "a\\b", "ff mpeg", "..", "é"] {
      let message =
        sidecars(vec![(name, sidecar(dir, "bin/ffmpeg"))], MAC).unwrap_err();
      assert!(
        message.contains(&format!(r#""desktop.sidecars" name "{name}""#)),
        "{name}: {message}"
      );
    }
    let message = sidecars(
      vec![
        ("ffmpeg", sidecar(dir, "bin/ffmpeg")),
        ("FFmpeg", sidecar(dir, "bin/FFmpeg")),
      ],
      MAC,
    )
    .unwrap_err();
    assert!(
      message.contains(r#"has both "ffmpeg" and "FFmpeg""#),
      "{message}"
    );
  }
}
