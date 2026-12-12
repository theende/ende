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
use ende_lib::standalone::binary::DesktopBundleMetadata;
use ende_lib::standalone::binary::DesktopSidecarMetadata;
use ende_lib::standalone::binary::SIDECAR_GRANT_PREFIX;
use ende_lib::standalone::binary::sidecar_grant_name;
use ende_runtime::ops::desktop::BundleHasher;

use super::desktop::is_macho_header;
use crate::sys::CliSys;

/// The files `desktop.resources` and `desktop.sidecars` put in an app for a
/// target.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BundleFiles {
  /// Sorted by destination.
  pub resources: Vec<BundleResource>,
  /// In the config's order.
  pub sidecars: Vec<BundleSidecar>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleResource {
  /// The file to copy, absolute. A symlink is copied as its target's contents.
  pub source: PathBuf,
  /// Where it goes, relative to the app's resources.
  pub destination: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleSidecar {
  pub name: String,
  /// The executable for the target, absolute.
  pub source: PathBuf,
  /// Its file name in the app: `<name>`, or `<name>.exe` for a Windows
  /// target.
  pub file_name: String,
  /// The entitlements plist macOS signs it with, absolute. Always `None` for
  /// other targets.
  pub entitlements: Option<PathBuf>,
}

/// Resolves `desktop.resources` and `desktop.sidecars` for `target_triple`,
/// and errors on an entry that can't be bundled: a sidecar name that isn't
/// a plain file name or differs from another only in case, a sidecar
/// without a file for the target, a destination that is absolute, has `..`
/// or is used twice (case-insensitively, as on macOS and Windows), a glob
/// that matches nothing, a symlink to a directory, or, for a macOS target, a
/// resource inside a nested bundle or a sidecar's entitlements that aren't a
/// plist file.
pub fn resolve_bundle_files(
  config: &DesktopConfig,
  target_triple: &str,
) -> Result<BundleFiles, AnyError> {
  let mut resources = Vec::new();
  for entry in config.resources.iter().flatten() {
    resources.extend(resolve_resource(entry)?);
  }
  let resources = check_destinations(resources)?;
  if target_triple.contains("apple-darwin") {
    check_no_nested_bundles(&resources)?;
  }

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
    check_native_executable(name, &source, target_triple)?;
    let entitlements = match &sidecar.entitlements {
      Some(path) if target_triple.contains("apple-darwin") => {
        check_entitlements(name, path)?;
        Some(path.clone())
      }
      _ => None,
    };
    sidecars.push(BundleSidecar {
      name: name.clone(),
      source,
      file_name: if windows {
        format!("{name}.exe")
      } else {
        name.clone()
      },
      entitlements,
    });
  }

  Ok(BundleFiles {
    resources,
    sidecars,
  })
}

/// Errors unless the sidecar `name`'s file `source` starts as an executable
/// for `target_triple` does: Mach-O, ELF or PE. A script isn't bundled as a
/// sidecar: macOS can't sign one in Contents/MacOS, and Windows can't start
/// one by itself. Reads only the first bytes; the CPU architecture isn't
/// checked.
fn check_native_executable(
  name: &str,
  source: &Path,
  target_triple: &str,
) -> Result<(), AnyError> {
  use std::io::Read;

  let mut header = Vec::with_capacity(8);
  std::fs::File::open(source)
    .and_then(|file| file.take(8).read_to_end(&mut header))
    .with_context(|| {
      format!("sidecar \"{name}\": can't read {}", source.display())
    })?;
  let (format, native) = if target_triple.contains("apple-darwin") {
    ("Mach-O", is_macho_header(&header))
  } else if target_triple.contains("windows") {
    ("PE", header.starts_with(b"MZ"))
  } else {
    ("ELF", header.starts_with(b"\x7fELF"))
  };
  if !native {
    bail!(
      "sidecar \"{name}\": {} isn't a native executable for {target_triple} \
       ({format}). Ship a script under \"desktop.resources\" instead, and run \
       it through an interpreter",
      source.display()
    );
  }
  Ok(())
}

/// Errors if a resource goes inside a folder named like a macOS bundle
/// (`.app`, `.framework`, ...). Its code would have to be signed as a bundle,
/// which macOS signing doesn't do for Contents/Resources yet.
fn check_no_nested_bundles(
  resources: &[BundleResource],
) -> Result<(), AnyError> {
  const BUNDLE_EXTENSIONS: [&str; 6] =
    ["app", "framework", "bundle", "plugin", "appex", "xpc"];
  for resource in resources {
    let Some(folders) = resource.destination.parent() else {
      continue;
    };
    let bundle = folders.components().find(|folder| {
      Path::new(folder.as_os_str())
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
          BUNDLE_EXTENSIONS.iter().any(|b| e.eq_ignore_ascii_case(b))
        })
    });
    if let Some(bundle) = bundle {
      bail!(
        "\"desktop.resources\" puts {} ({}) inside \"{}\", a nested bundle: \
         nested bundles under resources aren't supported yet. Sign and ship \
         such code another way, e.g. as a sidecar",
        destination_display(&resource.destination),
        resource.source.display(),
        bundle.as_os_str().to_string_lossy()
      );
    }
  }
  Ok(())
}

/// Errors unless `path`, the sidecar `name`'s
/// `desktop.sidecars.<name>.entitlements`, is a plist file holding a
/// dictionary, as `codesign --entitlements` takes.
fn check_entitlements(name: &str, path: &Path) -> Result<(), AnyError> {
  if !path.exists() {
    bail!(
      "sidecar \"{name}\": \"desktop.sidecars.{name}.entitlements\" names {}, \
       which doesn't exist",
      path.display()
    );
  }
  if !path.is_file() {
    bail!(
      "sidecar \"{name}\": entitlements {} isn't a file",
      path.display()
    );
  }
  let value = plist::Value::from_file(path).with_context(|| {
    format!(
      "sidecar \"{name}\": entitlements {} isn't a valid plist",
      path.display()
    )
  })?;
  if value.as_dictionary().is_none() {
    bail!(
      "sidecar \"{name}\": entitlements {} isn't a dictionary of \
       entitlements",
      path.display()
    );
  }
  Ok(())
}

/// Errors unless the run permission the app is built with, `allow_run`,
/// covers each sidecar in `files` and each of its `sidecar:<name>` entries
/// names one of them. Sidecars are never granted implicitly: the hint says
/// what to add.
pub fn check_sidecar_grants(
  files: &BundleFiles,
  allow_run: Option<&[String]>,
) -> Result<(), AnyError> {
  let declared = files
    .sidecars
    .iter()
    .map(|s| format!("\"{}\"", s.name))
    .collect::<Vec<_>>();
  for entry in allow_run.into_iter().flatten() {
    let Some(name) = sidecar_grant_name(entry) else {
      continue;
    };
    if !files.sidecars.iter().any(|s| s.name == name) {
      bail!(
        "the run permission \"{entry}\" names no sidecar in \
         \"desktop.sidecars\", which has {}",
        if declared.is_empty() {
          "none".to_string()
        } else {
          declared.join(", ")
        }
      );
    }
  }

  // An empty list allows running anything.
  if allow_run.is_some_and(|entries| entries.is_empty()) {
    return Ok(());
  }
  let missing = files
    .sidecars
    .iter()
    .map(|s| format!("{SIDECAR_GRANT_PREFIX}{}", s.name))
    .filter(|grant| !allow_run.into_iter().flatten().any(|e| e == grant))
    .collect::<Vec<_>>();
  if missing.is_empty() {
    return Ok(());
  }
  let names = missing
    .iter()
    .map(|grant| format!("\"{}\"", &grant[SIDECAR_GRANT_PREFIX.len()..]))
    .collect::<Vec<_>>();
  let (subject, pronoun) = match names.as_slice() {
    [name] => (format!("sidecar {name} has"), "it"),
    names => (format!("sidecars {} have", names.join(", ")), "them"),
  };
  // The whole list: a flag replaces the one in ende.json.
  let allow_run_flag = allow_run
    .into_iter()
    .flatten()
    .chain(&missing)
    .map(String::as_str)
    .collect::<Vec<_>>()
    .join(",");
  let grants = missing
    .iter()
    .map(|grant| format!("\"{grant}\""))
    .collect::<Vec<_>>()
    .join(", ");
  bail!(
    "{subject} no run permission, so the app couldn't start {pronoun}. Build \
     with --allow-run={allow_run_flag}, or add {grants} to \
     \"compile.permissions.run\" in ende.json and build with -P"
  );
}

/// The record of where `files` are that the app built for `target_triple`
/// carries, relative to its runtime library: in `Contents/MacOS` of a macOS
/// `.app`, next to the launcher in a Windows or Linux app dir, and in the
/// dev dir of a dev run, laid out flat on every OS (see
/// [`stage_dev_bundle_files`]).
pub fn desktop_bundle_metadata(
  files: &BundleFiles,
  target_triple: &str,
  dev_run: bool,
  bundle_hash: String,
) -> DesktopBundleMetadata {
  let resource_dir = if target_triple.contains("apple-darwin") && !dev_run {
    "../Resources"
  } else {
    FLAT_RESOURCES_DIR
  };
  DesktopBundleMetadata {
    resource_dir: resource_dir.to_string(),
    has_resources: !files.resources.is_empty(),
    sidecar_dir: ".".to_string(),
    sidecars: files
      .sidecars
      .iter()
      .map(|s| DesktopSidecarMetadata {
        name: s.name.clone(),
        file_name: s.file_name.clone(),
      })
      .collect(),
    bundle_hash,
  }
}

/// The SHA-256 of `files`, which the app carries and the updater compares
/// with a release's `bundleHash` (see [`BundleHasher`] for the encoding).
/// Resources go in sorted by their `/`-separated destination, then sidecars
/// sorted by name, so the hash doesn't depend on the config's order or the
/// host.
pub fn bundle_hash(files: &BundleFiles) -> Result<String, AnyError> {
  let read = |path: &Path| {
    std::fs::read(path)
      .with_context(|| format!("failed to read {}", path.display()))
  };
  let mut hasher = BundleHasher::default();
  let mut resources = files
    .resources
    .iter()
    .map(|r| (destination_display(&r.destination), &r.source))
    .collect::<Vec<_>>();
  resources.sort();
  for (destination, source) in resources {
    hasher.resource(&destination, &read(source)?);
  }
  let mut sidecars = files.sidecars.iter().collect::<Vec<_>>();
  sidecars.sort_by(|a, b| a.name.cmp(&b.name));
  for sidecar in sidecars {
    let entitlements = sidecar.entitlements.as_deref().map(read).transpose()?;
    hasher.sidecar(
      &sidecar.name,
      &sidecar.file_name,
      entitlements.as_deref(),
      &read(&sidecar.source)?,
    );
  }
  Ok(hasher.finish())
}

/// The folder `desktop.resources` go in, in a Windows or Linux app dir and
/// next to the runtime library of a dev run.
pub const FLAT_RESOURCES_DIR: &str = "resources";

/// Copies `files` into a macOS `.app`: resources to
/// `Contents/Resources/<destination>`, sidecars to `Contents/MacOS/<name>`.
/// Returns the sidecars' paths, relative to `app_bundle`.
pub fn stage_macos_bundle_files(
  app_bundle: &Path,
  files: &BundleFiles,
) -> Result<Vec<PathBuf>, AnyError> {
  let contents = app_bundle.join("Contents");
  stage_bundle_files(
    files,
    &contents.join("Resources"),
    &contents.join("MacOS"),
    &[],
  )?;
  Ok(
    files
      .sidecars
      .iter()
      .map(|s| Path::new("Contents").join("MacOS").join(&s.file_name))
      .collect(),
  )
}

/// Copies `files` into a Windows or Linux app dir: resources to
/// `resources/<destination>`, sidecars next to the launcher. `reserved` names
/// files the packaging adds to the app dir later, which a sidecar can't take.
/// Returns the sidecars' paths, relative to `app_dir`.
pub fn stage_flat_bundle_files(
  app_dir: &Path,
  files: &BundleFiles,
  reserved: &[String],
) -> Result<Vec<PathBuf>, AnyError> {
  if !files.resources.is_empty()
    && let Some(existing) = entry_named(app_dir, FLAT_RESOURCES_DIR)
  {
    bail!(
      "\"desktop.resources\" go in {}, but the app already has {}",
      app_dir.join(FLAT_RESOURCES_DIR).display(),
      existing.display()
    );
  }
  stage_bundle_files(
    files,
    &app_dir.join(FLAT_RESOURCES_DIR),
    app_dir,
    reserved,
  )?;
  Ok(
    files
      .sidecars
      .iter()
      .map(|s| PathBuf::from(&s.file_name))
      .collect(),
  )
}

/// Copies `files` next to the runtime library of a dev run (`--hmr`,
/// `--inspect`), laid out as in a Windows or Linux app dir: resources to
/// `resources/<destination>`, sidecars next to the library. Replaces the
/// copies an earlier run left.
pub fn stage_dev_bundle_files(
  runtime_library: &Path,
  files: &BundleFiles,
) -> Result<(), AnyError> {
  let dev_dir = runtime_library.parent().unwrap_or(Path::new("."));
  let library_name = runtime_library
    .file_name()
    .map(|name| name.to_string_lossy())
    .unwrap_or_default();
  for sidecar in &files.sidecars {
    if sidecar.file_name.eq_ignore_ascii_case(&library_name) {
      bail!(
        "sidecar \"{}\" would replace the app's runtime library {}. Rename \
         the sidecar in \"desktop.sidecars\"",
        sidecar.name,
        runtime_library.display()
      );
    }
    // What can't be removed is reported by the staging below.
    let _ = std::fs::remove_file(dev_dir.join(&sidecar.file_name));
  }
  let resources_dir = dev_dir.join(FLAT_RESOURCES_DIR);
  match std::fs::remove_dir_all(&resources_dir) {
    Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
      return Err(err).with_context(|| {
        format!("failed to clear {}", resources_dir.display())
      });
    }
    _ => {}
  }
  stage_flat_bundle_files(dev_dir, files, &[])?;
  Ok(())
}

/// Copies each resource to `resources_dir/<destination>` and each sidecar to
/// `sidecar_dir/<file_name>`. Checks first that none would replace a file the
/// app has (sidecar names ignoring case, as macOS and Windows file systems
/// do) or take a name in `reserved`, so a failed check copies nothing.
fn stage_bundle_files(
  files: &BundleFiles,
  resources_dir: &Path,
  sidecar_dir: &Path,
  reserved: &[String],
) -> Result<(), AnyError> {
  for sidecar in &files.sidecars {
    let takes_resources_dir = !files.resources.is_empty()
      && resources_dir.parent() == Some(sidecar_dir)
      && resources_dir.file_name().is_some_and(|name| {
        name
          .to_string_lossy()
          .eq_ignore_ascii_case(&sidecar.file_name)
      });
    if takes_resources_dir
      || reserved
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&sidecar.file_name))
      || entry_named(sidecar_dir, &sidecar.file_name).is_some()
    {
      bail!(
        "sidecar \"{}\" would be bundled as {}, a name the app already uses. \
         Rename the sidecar in \"desktop.sidecars\"",
        sidecar.name,
        sidecar_dir.join(&sidecar.file_name).display()
      );
    }
  }
  for resource in &files.resources {
    let destination = resources_dir.join(&resource.destination);
    if std::fs::symlink_metadata(&destination).is_ok() {
      bail!(
        "\"desktop.resources\" copies {} to \"{}\", which would replace {}, \
         part of the app. Choose another destination",
        resource.source.display(),
        destination_display(&resource.destination),
        destination.display()
      );
    }
  }

  for resource in &files.resources {
    let destination = resources_dir.join(&resource.destination);
    if let Some(parent) = destination.parent() {
      std::fs::create_dir_all(parent)
        .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    copy_file(&resource.source, &destination, 0o644)?;
  }
  for sidecar in &files.sidecars {
    copy_file(
      &sidecar.source,
      &sidecar_dir.join(&sidecar.file_name),
      0o755,
    )?;
  }
  Ok(())
}

/// The entry of `dir` named `name`, ignoring ASCII case.
fn entry_named(dir: &Path, name: &str) -> Option<PathBuf> {
  std::fs::read_dir(dir)
    .ok()?
    .flatten()
    .find(|entry| {
      entry
        .file_name()
        .to_string_lossy()
        .eq_ignore_ascii_case(name)
    })
    .map(|entry| entry.path())
}

/// Copies `source` (a symlink's target, never the link) to `destination`,
/// with the Unix mode `mode`.
fn copy_file(
  source: &Path,
  destination: &Path,
  mode: u32,
) -> Result<(), AnyError> {
  std::fs::copy(source, destination).with_context(|| {
    format!(
      "failed to copy {} to {}",
      source.display(),
      destination.display()
    )
  })?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
      destination,
      std::fs::Permissions::from_mode(mode),
    )
    .with_context(|| {
      format!("failed to set the mode of {}", destination.display())
    })?;
  }
  #[cfg(not(unix))]
  let _ = mode;
  Ok(())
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
    write_bytes(dir, path, b"x");
  }

  fn write_bytes(dir: &Path, path: &str, contents: &[u8]) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
  }

  const LINUX: &str = "x86_64-unknown-linux-gnu";

  /// The start of an executable for `target`, which is all the checks read.
  fn native_header(target: &str) -> &'static [u8] {
    match target {
      MAC => b"\xcf\xfa\xed\xfefake",
      WINDOWS => b"MZfake",
      _ => b"\x7fELFfake",
    }
  }

  /// A sidecar file for `target` at `path`.
  fn write_exe(dir: &Path, path: &str, target: &str) {
    write_bytes(dir, path, native_header(target));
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
      entitlements: None,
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
  fn nested_bundles_are_refused_for_macos() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "vendor/Helper.APP/Contents/Info.plist");
    write(dir, "vendor/theme.app.json");
    let config = |to: &str| DesktopConfig {
      resources: Some(vec![copy(dir, "vendor/", to)]),
      ..Default::default()
    };

    let message = resolve_bundle_files(&config("tools/"), MAC)
      .map(|_| ())
      .map_err(|err| format!("{err:#}"))
      .unwrap_err();
    assert!(
      message.contains("tools/Helper.APP/Contents/Info.plist")
        && message.contains("\"Helper.APP\"")
        && message.contains("aren't supported yet")
        && message.contains("sidecar"),
      "{message}"
    );
    for (to, bundle) in [
      ("Kit.framework/", "Kit.framework"),
      ("x.Bundle/", "x.Bundle"),
      ("x.plugin/", "x.plugin"),
      ("x.appex/", "x.appex"),
      ("x.xpc/", "x.xpc"),
    ] {
      let message = resolve_bundle_files(&config(to), MAC)
        .map(|_| ())
        .map_err(|err| format!("{err:#}"))
        .unwrap_err();
      assert!(
        message.contains(&format!("\"{bundle}\"")),
        "{to}: {message}"
      );
    }
    // Only macOS has bundles; a file named like one isn't one.
    for target in [LINUX, WINDOWS] {
      assert_eq!(
        resolve_bundle_files(&config("tools/"), target)
          .unwrap()
          .resources
          .len(),
        2
      );
    }
    let only_json = DesktopConfig {
      resources: Some(vec![copy(dir, "vendor/theme.app.json", "x.app")]),
      ..Default::default()
    };
    assert_eq!(
      resolve_bundle_files(&only_json, MAC)
        .unwrap()
        .resources
        .len(),
      1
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
    write_exe(dir, "bin/ffmpeg-aarch64-apple-darwin", MAC);
    write_exe(dir, "bin/ffmpeg-x86_64-pc-windows-msvc.exe", WINDOWS);

    assert_eq!(
      sidecars(vec![("ffmpeg", sidecar(dir, "bin/ffmpeg"))], MAC).unwrap(),
      vec![BundleSidecar {
        name: "ffmpeg".to_string(),
        source: dir.join("bin/ffmpeg-aarch64-apple-darwin"),
        file_name: "ffmpeg".to_string(),
        entitlements: None,
      }]
    );
    assert_eq!(
      sidecars(vec![("ffmpeg", sidecar(dir, "bin/ffmpeg"))], WINDOWS).unwrap(),
      vec![BundleSidecar {
        name: "ffmpeg".to_string(),
        source: dir.join("bin/ffmpeg-x86_64-pc-windows-msvc.exe"),
        file_name: "ffmpeg.exe".to_string(),
        entitlements: None,
      }]
    );
  }

  #[test]
  fn sidecar_target_override() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write_exe(dir, "vendor/ffmpeg.exe", WINDOWS);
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
    write_exe(dir, "bin/ffmpeg-aarch64-apple-darwin", MAC);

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

  const ENTITLEMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>com.apple.security.cs.allow-jit</key>
	<true/>
</dict>
</plist>
"#;

  #[test]
  fn sidecar_entitlements() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write_exe(dir, "bin/ffmpeg-aarch64-apple-darwin", MAC);
    write_exe(dir, "bin/ffmpeg-x86_64-unknown-linux-gnu", LINUX);
    write_bytes(dir, "ffmpeg.entitlements", ENTITLEMENTS.as_bytes());
    let with_entitlements = |path: &str| {
      let mut ffmpeg = sidecar(dir, "bin/ffmpeg");
      ffmpeg.entitlements = Some(dir.join(path));
      vec![("ffmpeg", ffmpeg)]
    };

    assert_eq!(
      sidecars(with_entitlements("ffmpeg.entitlements"), MAC).unwrap()[0]
        .entitlements,
      Some(dir.join("ffmpeg.entitlements"))
    );
    // Entitlements are macOS only: other targets neither check nor use them.
    assert_eq!(
      sidecars(with_entitlements("missing.plist"), LINUX).unwrap()[0]
        .entitlements,
      None
    );

    let message =
      sidecars(with_entitlements("missing.plist"), MAC).unwrap_err();
    assert!(
      message.contains(r#""desktop.sidecars.ffmpeg.entitlements""#)
        && message.contains(&dir.join("missing.plist").display().to_string())
        && message.contains("doesn't exist"),
      "{message}"
    );
    let message = sidecars(with_entitlements("bin"), MAC).unwrap_err();
    assert!(message.contains("isn't a file"), "{message}");
    write(dir, "broken.plist");
    let message = sidecars(with_entitlements("broken.plist"), MAC).unwrap_err();
    assert!(
      message.contains(r#"sidecar "ffmpeg""#)
        && message.contains("isn't a valid plist"),
      "{message}"
    );
    write_bytes(
      dir,
      "array.plist",
      br#"<plist version="1.0"><array/></plist>"#,
    );
    let message = sidecars(with_entitlements("array.plist"), MAC).unwrap_err();
    assert!(message.contains("isn't a dictionary"), "{message}");
  }

  #[test]
  fn sidecar_names() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for name in ["ffmpeg", "FFmpeg", "a.b_c-1"] {
      write_exe(dir, &format!("bin/{name}-aarch64-apple-darwin"), MAC);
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

  /// The start of a 64-bit Mach-O file, which is all the macOS staging checks.
  const MACH_O: &[u8] = b"\xcf\xfa\xed\xfefake";

  /// `data/a.txt` as a resource and `sidecar` as the sidecar `ffmpeg`, both
  /// written under `src` (the sidecar not executable).
  fn bundle_files(src: &Path, sidecar: &[u8], file_name: &str) -> BundleFiles {
    write(src, "data/a.txt");
    std::fs::write(src.join("ffmpeg-bin"), sidecar).unwrap();
    BundleFiles {
      resources: vec![BundleResource {
        source: src.join("data/a.txt"),
        destination: Path::new("data").join("a.txt"),
      }],
      sidecars: vec![BundleSidecar {
        name: "ffmpeg".to_string(),
        source: src.join("ffmpeg-bin"),
        file_name: file_name.to_string(),
        entitlements: None,
      }],
    }
  }

  /// A Linux app dir as packaging leaves it before the bundle files go in.
  fn flat_app(parent: &Path) -> PathBuf {
    let app = parent.join("MyApp");
    write(&app, "MyApp");
    write(&app, "MyApp.so");
    write(&app, "libcef.so");
    write(&app, "AppIcon.png");
    app
  }

  /// A macOS app as packaging leaves it before the bundle files go in.
  fn macos_app(parent: &Path) -> PathBuf {
    let app = parent.join("MyApp.app");
    write(&app, "Contents/MacOS/laufey_webview");
    write(&app, "Contents/MacOS/libruntime.dylib");
    write(&app, "Contents/Resources/AppIcon.icns");
    app
  }

  #[cfg(unix)]
  fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
      .unwrap()
      .permissions()
      .mode()
      & 0o7777
  }

  #[test]
  fn stages_resources_and_sidecars_in_a_flat_app_dir() {
    let dir = tempfile::tempdir().unwrap();
    let app = flat_app(dir.path());
    let files = bundle_files(&dir.path().join("src"), b"\x7fELF", "ffmpeg");

    let sidecars = stage_flat_bundle_files(&app, &files, &[]).unwrap();
    assert_eq!(sidecars, vec![PathBuf::from("ffmpeg")]);
    assert_eq!(
      std::fs::read(app.join("resources/data/a.txt")).unwrap(),
      b"x"
    );
    assert_eq!(std::fs::read(app.join("ffmpeg")).unwrap(), b"\x7fELF");
    #[cfg(unix)]
    {
      assert_eq!(mode(&app.join("ffmpeg")), 0o755);
      assert_eq!(mode(&app.join("resources/data/a.txt")), 0o644);
    }
  }

  #[test]
  fn stages_resources_and_sidecars_in_a_macos_app() {
    let dir = tempfile::tempdir().unwrap();
    let app = macos_app(dir.path());
    let files = bundle_files(&dir.path().join("src"), MACH_O, "ffmpeg");

    let sidecars = stage_macos_bundle_files(&app, &files).unwrap();
    assert_eq!(sidecars, vec![Path::new("Contents/MacOS/ffmpeg")]);
    assert_eq!(
      std::fs::read(app.join("Contents/Resources/data/a.txt")).unwrap(),
      b"x"
    );
    assert_eq!(
      std::fs::read(app.join("Contents/MacOS/ffmpeg")).unwrap(),
      MACH_O
    );
    #[cfg(unix)]
    assert_eq!(mode(&app.join("Contents/MacOS/ffmpeg")), 0o755);
  }

  #[test]
  fn sidecars_must_be_native_executables() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (target, format) in [(MAC, "Mach-O"), (LINUX, "ELF"), (WINDOWS, "PE")] {
      let exe = if target == WINDOWS { ".exe" } else { "" };
      write_bytes(
        dir,
        &format!("script-{target}{exe}"),
        b"#!/bin/sh\necho hi\n",
      );
      let message =
        sidecars(vec![("script", sidecar(dir, "script"))], target).unwrap_err();
      let file = dir.join(format!("script-{target}{exe}"));
      assert!(
        message.contains(r#"sidecar "script""#)
          && message.contains(&file.display().to_string())
          && message.contains(&format!("for {target} ({format})"))
          && message.contains(r#""desktop.resources""#)
          && message.contains("interpreter"),
        "{target}: {message}"
      );

      write_exe(dir, &format!("native-{target}{exe}"), target);
      assert_eq!(
        sidecars(vec![("native", sidecar(dir, "native"))], target)
          .unwrap()
          .len(),
        1,
        "{target}"
      );
    }

    // The format must be the target's.
    write_bytes(dir, &format!("elf-{MAC}"), native_header(LINUX));
    let message =
      sidecars(vec![("elf", sidecar(dir, "elf"))], MAC).unwrap_err();
    assert!(message.contains("(Mach-O)"), "{message}");

    // Thin 32- and 64-bit and fat Mach-O, either endian; a fat header
    // counts two architectures in its own byte order.
    for (magic, count) in [
      (0xfeedface_u32, [0; 4]),
      (0xcefaedfe, [0; 4]),
      (0xfeedfacf, [0; 4]),
      (0xcffaedfe, [0; 4]),
      (0xcafebabe, 2_u32.to_be_bytes()),
      (0xbebafeca, 2_u32.to_le_bytes()),
      (0xcafebabf, 2_u32.to_be_bytes()),
      (0xbfbafeca, 2_u32.to_le_bytes()),
    ] {
      let header = [magic.to_be_bytes(), count].concat();
      write_bytes(dir, &format!("m-{MAC}"), &header);
      assert!(
        sidecars(vec![("m", sidecar(dir, "m"))], MAC).is_ok(),
        "{magic:x}"
      );
    }

    // A Java class file starts with the fat magic, then its version.
    write_bytes(
      dir,
      &format!("java-{MAC}"),
      b"\xca\xfe\xba\xbe\x00\x00\x00\x41",
    );
    let message =
      sidecars(vec![("java", sidecar(dir, "java"))], MAC).unwrap_err();
    assert!(message.contains("(Mach-O)"), "{message}");

    // A file too short to have a header.
    write_bytes(dir, &format!("empty-{LINUX}"), b"");
    let message =
      sidecars(vec![("empty", sidecar(dir, "empty"))], LINUX).unwrap_err();
    assert!(message.contains("(ELF)"), "{message}");
  }

  #[cfg(unix)]
  #[test]
  fn symlinked_sources_are_copied_as_files() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let app = flat_app(dir.path());
    let src = dir.path().join("src");
    let mut files = bundle_files(&src, b"\x7fELF", "ffmpeg");
    symlink(src.join("data/a.txt"), src.join("link.txt")).unwrap();
    symlink(src.join("ffmpeg-bin"), src.join("ffmpeg-link")).unwrap();
    files.resources[0].source = src.join("link.txt");
    files.sidecars[0].source = src.join("ffmpeg-link");

    stage_flat_bundle_files(&app, &files, &[]).unwrap();
    for (path, contents) in [
      (app.join("resources/data/a.txt"), &b"x"[..]),
      (app.join("ffmpeg"), &b"\x7fELF"[..]),
    ] {
      assert!(!std::fs::symlink_metadata(&path).unwrap().is_symlink());
      assert_eq!(std::fs::read(&path).unwrap(), contents);
    }
    assert_eq!(mode(&app.join("ffmpeg")), 0o755);
  }

  #[test]
  fn refuses_to_replace_what_the_app_has() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    let stage = |name: &str, reserved: &[String]| {
      let app =
        flat_app(&dir.path().join(format!("{name}-{}", reserved.len())));
      let files = bundle_files(&src, b"\x7fELF", name);
      let result = stage_flat_bundle_files(&app, &files, reserved)
        .map_err(|err| format!("{err:#}"));
      (app, result)
    };

    // A laufey file, the launcher (whatever the case: macOS and Windows file
    // systems ignore it), the resources folder, or a file packaging adds
    // later.
    for name in ["libcef.so", "myapp", "MyApp.so", "Resources", "AppRun"] {
      let (app, result) = stage(name, &["AppRun".to_string()]);
      let message = result.unwrap_err();
      assert!(
        message.contains(r#"sidecar "ffmpeg""#)
          && message.contains(&app.join(name).display().to_string())
          && message.contains("\"desktop.sidecars\""),
        "{name}: {message}"
      );
      // Nothing is copied when a check fails.
      assert!(!app.join("resources").exists(), "{name}");
    }
    let (app, _) = stage("libcef.so", &[]);
    assert_eq!(std::fs::read(app.join("libcef.so")).unwrap(), b"x");

    // A laufey folder called `resources`.
    let app = flat_app(&dir.path().join("laufey-resources"));
    write(&app, "Resources/laufey.pak");
    let files = bundle_files(&src, b"\x7fELF", "ffmpeg");
    let message = format!(
      "{:#}",
      stage_flat_bundle_files(&app, &files, &[]).unwrap_err()
    );
    assert!(
      message.contains("\"desktop.resources\"")
        && message.contains(&app.join("Resources").display().to_string()),
      "{message}"
    );
    assert!(!app.join("ffmpeg").exists());

    // A resource on a file the app has.
    let app = macos_app(&dir.path().join("macos"));
    let mut files = bundle_files(&src, MACH_O, "ffmpeg");
    files.resources[0].destination = PathBuf::from("AppIcon.icns");
    let message =
      format!("{:#}", stage_macos_bundle_files(&app, &files).unwrap_err());
    assert!(
      message.contains(r#"to "AppIcon.icns""#)
        && message.contains(
          &app
            .join("Contents")
            .join("Resources")
            .join("AppIcon.icns")
            .display()
            .to_string()
        ),
      "{message}"
    );
    assert_eq!(
      std::fs::read(app.join("Contents/Resources/AppIcon.icns")).unwrap(),
      b"x"
    );
    assert!(!app.join("Contents/MacOS/ffmpeg").exists());
  }

  #[test]
  fn dev_runs_get_the_flat_layout_and_replace_earlier_copies() {
    let dir = tempfile::tempdir().unwrap();
    let dev = dir.path().join("dev");
    write(&dev, "libapp.dylib");
    let library = dev.join("libapp.dylib");
    let src = dir.path().join("src");
    let mut files = bundle_files(&src, b"one", "ffmpeg");
    write(&src, "data/b.txt");
    files.resources.push(BundleResource {
      source: src.join("data/b.txt"),
      destination: Path::new("data").join("b.txt"),
    });

    stage_dev_bundle_files(&library, &files).unwrap();
    assert!(dev.join("resources/data/a.txt").is_file());
    assert!(dev.join("resources/data/b.txt").is_file());
    assert_eq!(std::fs::read(dev.join("ffmpeg")).unwrap(), b"one");

    // The next run replaces them, and drops a resource no longer configured.
    std::fs::write(src.join("ffmpeg-bin"), b"two").unwrap();
    files.resources.pop();
    stage_dev_bundle_files(&library, &files).unwrap();
    assert!(dev.join("resources/data/a.txt").is_file());
    assert!(!dev.join("resources/data/b.txt").exists());
    assert_eq!(std::fs::read(dev.join("ffmpeg")).unwrap(), b"two");
    #[cfg(unix)]
    assert_eq!(mode(&dev.join("ffmpeg")), 0o755);

    // A sidecar can't take the runtime library's name.
    files.sidecars[0].file_name = "LibApp.dylib".to_string();
    let message = format!(
      "{:#}",
      stage_dev_bundle_files(&library, &files).unwrap_err()
    );
    assert!(message.contains(r#"sidecar "ffmpeg""#), "{message}");
    assert_eq!(std::fs::read(&library).unwrap(), b"x");
  }

  /// Joins `relative` (a `desktop_bundle` dir, `/`-separated) onto `dir`,
  /// leaving `..` for the file system.
  fn bundle_dir(dir: &Path, relative: &str) -> PathBuf {
    relative
      .split('/')
      .fold(dir.to_path_buf(), |path, part| path.join(part))
  }

  #[test]
  fn bundle_metadata_finds_the_files_from_the_runtime_library() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");

    // macOS: the library is in Contents/MacOS, resources in
    // Contents/Resources.
    let app = macos_app(dir.path());
    let files = bundle_files(&src, MACH_O, "ffmpeg");
    stage_macos_bundle_files(&app, &files).unwrap();
    let library_dir = app.join("Contents").join("MacOS");
    let metadata = desktop_bundle_metadata(&files, MAC, false, String::new());
    assert_eq!(metadata.resource_dir, "../Resources");
    assert!(
      bundle_dir(&library_dir, &metadata.resource_dir)
        .join("data")
        .join("a.txt")
        .is_file()
    );
    assert!(
      bundle_dir(&library_dir, &metadata.sidecar_dir)
        .join(&metadata.sidecars[0].file_name)
        .is_file()
    );

    // Windows and Linux: the library is next to the launcher.
    for (target, file_name) in [(LINUX, "ffmpeg"), (WINDOWS, "ffmpeg.exe")] {
      let parent = dir.path().join(target);
      let app = flat_app(&parent);
      let files = bundle_files(&src, b"\x7fELF", file_name);
      stage_flat_bundle_files(&app, &files, &[]).unwrap();
      let metadata =
        desktop_bundle_metadata(&files, target, false, String::new());
      assert_eq!(metadata.resource_dir, "resources");
      assert!(
        bundle_dir(&app, &metadata.resource_dir)
          .join("data")
          .join("a.txt")
          .is_file()
      );
      assert_eq!(metadata.sidecars[0].file_name, file_name);
      assert!(
        bundle_dir(&app, &metadata.sidecar_dir)
          .join(file_name)
          .is_file()
      );
    }

    // A dev run: next to the library in the dev dir, on macOS too.
    let dev = dir.path().join("dev");
    write(&dev, "libapp.dylib");
    let files = bundle_files(&src, MACH_O, "ffmpeg");
    stage_dev_bundle_files(&dev.join("libapp.dylib"), &files).unwrap();
    for target in [MAC, LINUX] {
      let metadata =
        desktop_bundle_metadata(&files, target, true, String::new());
      assert_eq!(metadata.resource_dir, "resources");
      assert!(
        bundle_dir(&dev, &metadata.resource_dir)
          .join("data")
          .join("a.txt")
          .is_file()
      );
      assert!(
        bundle_dir(&dev, &metadata.sidecar_dir)
          .join("ffmpeg")
          .is_file()
      );
    }
  }

  #[test]
  fn bundle_metadata_lists_sidecars_and_whether_there_are_resources() {
    let dir = tempfile::tempdir().unwrap();
    let mut files = bundle_files(dir.path(), MACH_O, "ffmpeg");
    let metadata = desktop_bundle_metadata(&files, MAC, false, String::new());
    assert!(metadata.has_resources);
    assert_eq!(
      metadata.sidecars,
      vec![DesktopSidecarMetadata {
        name: "ffmpeg".to_string(),
        file_name: "ffmpeg".to_string(),
      }]
    );
    files.resources.clear();
    files.sidecars.clear();
    let metadata = desktop_bundle_metadata(&files, MAC, false, String::new());
    assert!(!metadata.has_resources);
    assert!(metadata.sidecars.is_empty());
  }

  #[test]
  fn bundle_metadata_carries_the_bundle_hash() {
    let files = BundleFiles::default();
    let metadata = desktop_bundle_metadata(&files, MAC, false, "ab".repeat(32));
    assert_eq!(metadata.bundle_hash, "ab".repeat(32));
  }

  /// Two resources and two sidecars, one with entitlements, under `src`.
  fn hashed_files(src: &Path) -> BundleFiles {
    write_bytes(src, "a.b", b"dot");
    write_bytes(src, "a/b", b"nested");
    write_bytes(src, "ffmpeg-bin", b"ffmpeg");
    write_bytes(src, "tool-bin", b"tool");
    write_bytes(src, "tool.entitlements", b"plist");
    BundleFiles {
      resources: vec![
        BundleResource {
          source: src.join("a/b"),
          destination: Path::new("a").join("b"),
        },
        BundleResource {
          source: src.join("a.b"),
          destination: PathBuf::from("a.b"),
        },
      ],
      sidecars: vec![
        BundleSidecar {
          name: "tool".to_string(),
          source: src.join("tool-bin"),
          file_name: "tool".to_string(),
          entitlements: Some(src.join("tool.entitlements")),
        },
        BundleSidecar {
          name: "ffmpeg".to_string(),
          source: src.join("ffmpeg-bin"),
          file_name: "ffmpeg".to_string(),
          entitlements: None,
        },
      ],
    }
  }

  #[test]
  fn bundle_hash_is_defined_on_slash_destinations_and_sorted_names() {
    // The definition the docs give, on every host: resources by their
    // `/`-separated destination ("a.b" sorts before "a/b"), then sidecars
    // by name.
    let dir = tempfile::tempdir().unwrap();
    let files = hashed_files(dir.path());
    let mut hasher = BundleHasher::default();
    hasher.resource("a.b", b"dot");
    hasher.resource("a/b", b"nested");
    hasher.sidecar("ffmpeg", "ffmpeg", None, b"ffmpeg");
    hasher.sidecar("tool", "tool", Some(b"plist"), b"tool");
    assert_eq!(bundle_hash(&files).unwrap(), hasher.finish());
  }

  #[test]
  fn bundle_hash_ignores_the_config_order() {
    let dir = tempfile::tempdir().unwrap();
    let files = hashed_files(dir.path());
    let mut reversed = files.clone();
    reversed.resources.reverse();
    reversed.sidecars.reverse();
    assert_eq!(
      bundle_hash(&files).unwrap(),
      bundle_hash(&reversed).unwrap()
    );
  }

  #[test]
  fn bundle_hash_changes_with_any_bundled_file() {
    let dir = tempfile::tempdir().unwrap();
    let files = hashed_files(dir.path());
    let hash = bundle_hash(&files).unwrap();
    assert_ne!(hash, ende_runtime::ops::desktop::empty_bundle_hash());
    let changed = |change: &dyn Fn(&mut BundleFiles)| {
      let other = tempfile::tempdir().unwrap();
      let mut files = hashed_files(other.path());
      change(&mut files);
      bundle_hash(&files).unwrap()
    };
    // Unchanged, from another folder: the sources' paths don't count.
    assert_eq!(changed(&|_| {}), hash);
    let changes: [&dyn Fn(&mut BundleFiles); 6] = [
      &|f| std::fs::write(&f.resources[0].source, b"nestEd").unwrap(),
      &|f| f.resources[0].destination = Path::new("a").join("c"),
      &|f| std::fs::write(&f.sidecars[1].source, b"ffmpeG").unwrap(),
      &|f| f.sidecars[1].file_name = "ffmpeg.exe".to_string(),
      &|f| {
        let entitlements = f.sidecars[0].entitlements.as_ref().unwrap();
        std::fs::write(entitlements, b"plisT").unwrap();
      },
      &|f| f.sidecars[0].entitlements = None,
    ];
    for (i, change) in changes.iter().enumerate() {
      assert_ne!(changed(change), hash, "change {i}");
    }
  }

  #[test]
  fn bundle_hash_of_no_files_is_the_empty_bundle_hash() {
    assert_eq!(
      bundle_hash(&BundleFiles::default()).unwrap(),
      ende_runtime::ops::desktop::empty_bundle_hash()
    );
  }

  fn sidecar_named(name: &str) -> BundleSidecar {
    BundleSidecar {
      name: name.to_string(),
      source: PathBuf::from(name),
      file_name: name.to_string(),
      entitlements: None,
    }
  }

  fn check_grants(
    sidecars: &[&str],
    allow_run: Option<&[&str]>,
  ) -> Result<(), String> {
    let files = BundleFiles {
      resources: Vec::new(),
      sidecars: sidecars.iter().map(|name| sidecar_named(name)).collect(),
    };
    let allow_run = allow_run.map(|entries| {
      entries.iter().map(ToString::to_string).collect::<Vec<_>>()
    });
    check_sidecar_grants(&files, allow_run.as_deref())
      .map_err(|err| format!("{err:#}"))
  }

  #[test]
  fn sidecars_need_a_run_grant() {
    assert_eq!(check_grants(&[], None), Ok(()));
    assert_eq!(check_grants(&["ffmpeg"], Some(&["sidecar:ffmpeg"])), Ok(()));
    // An empty list allows everything, sidecars included.
    assert_eq!(check_grants(&["ffmpeg"], Some(&[])), Ok(()));

    assert_eq!(
      check_grants(&["ffmpeg"], None),
      Err(
        "sidecar \"ffmpeg\" has no run permission, so the app couldn't start \
         it. Build with --allow-run=sidecar:ffmpeg, or add \"sidecar:ffmpeg\" \
         to \"compile.permissions.run\" in ende.json and build with -P"
          .to_string()
      )
    );
    // The hint keeps the entries the app already has.
    assert_eq!(
      check_grants(&["ffmpeg", "tool", "x"], Some(&["curl", "sidecar:x"])),
      Err(
        "sidecars \"ffmpeg\", \"tool\" have no run permission, so the app \
         couldn't start them. Build with \
         --allow-run=curl,sidecar:x,sidecar:ffmpeg,sidecar:tool, or add \
         \"sidecar:ffmpeg\", \"sidecar:tool\" to \"compile.permissions.run\" \
         in ende.json and build with -P"
          .to_string()
      )
    );
    // Names match exactly, as the app's grant would.
    assert!(check_grants(&["ffmpeg"], Some(&["sidecar:FFmpeg"])).is_err());
  }

  #[test]
  fn sidecar_grants_must_name_a_sidecar() {
    assert_eq!(
      check_grants(&["ffmpeg", "tool"], Some(&["sidecar:ffprobe"])),
      Err(
        "the run permission \"sidecar:ffprobe\" names no sidecar in \
         \"desktop.sidecars\", which has \"ffmpeg\", \"tool\""
          .to_string()
      )
    );
    // Also when the app has no sidecars at all.
    assert_eq!(
      check_grants(&[], Some(&["sidecar:ffmpeg"])),
      Err(
        "the run permission \"sidecar:ffmpeg\" names no sidecar in \
         \"desktop.sidecars\", which has none"
          .to_string()
      )
    );
  }
}
