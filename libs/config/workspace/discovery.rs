// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use deno_path_util::normalize_path;
use deno_path_util::url_from_directory_path;
use deno_path_util::url_from_file_path;
use deno_path_util::url_parent;
use deno_path_util::url_to_file_path;
use ende_maybe_sync::new_rc;
use indexmap::IndexSet;
use sys_traits::FsCanonicalize;
use sys_traits::FsMetadata;
use sys_traits::FsRead;
use sys_traits::FsReadDir;
use url::Url;

use super::ResolveWorkspaceLinkError;
use super::ResolveWorkspaceLinkErrorKind;
use super::ResolveWorkspaceMemberError;
use super::ResolveWorkspaceMemberErrorKind;
use super::UrlRc;
use super::VendorEnablement;
use super::WorkspaceDiscoverError;
use super::WorkspaceDiscoverErrorKind;
use super::WorkspaceDiscoverOptions;
use super::WorkspaceDiscoverStart;
use super::WorkspaceRc;
use crate::ende_json::CONFIG_FILE_NAMES;
use crate::ende_json::ConfigFile;
use crate::ende_json::ConfigFileRc;
use crate::glob::FileCollector;
use crate::glob::FilePatterns;
use crate::glob::PathGlobMatch;
use crate::glob::PathOrPattern;
use crate::glob::PathOrPatternSet;
use crate::glob::is_glob_pattern;
use crate::workspace::ConfigReadError;
use crate::workspace::Workspace;

/// File names that identify a workspace member or link directory.
const MEMBER_CONFIG_FILE_NAMES: [&str; 4] = [
  CONFIG_FILE_NAMES[0],
  CONFIG_FILE_NAMES[1],
  CONFIG_FILE_NAMES[2],
  CONFIG_FILE_NAMES[3],
];

/// A folder containing an Ende config file. Ende ignores `package.json`.
#[derive(Debug)]
pub struct ConfigFolder(ConfigFileRc);

impl ConfigFolder {
  pub fn folder_url(&self) -> Url {
    url_parent(&self.0.specifier)
  }

  pub fn has_workspace_members(&self) -> bool {
    self.0.json.workspace.is_some()
  }

  pub fn ende_json(&self) -> &ConfigFileRc {
    &self.0
  }

  pub fn into_ende_json(self) -> ConfigFileRc {
    self.0
  }
}

#[derive(Debug)]
pub enum ConfigFileDiscovery {
  None { maybe_vendor_dir: Option<PathBuf> },
  Workspace { workspace: WorkspaceRc },
}

impl ConfigFileDiscovery {
  fn root_config_specifier(&self) -> Option<Cow<'_, Url>> {
    match self {
      Self::None { .. } => None,
      Self::Workspace { workspace, .. } => {
        let root_folder_configs = workspace.root_folder_configs();
        root_folder_configs
          .ende_json
          .as_ref()
          .map(|ende_json| Cow::Borrowed(&ende_json.specifier))
      }
    }
  }
}

fn config_folder_config_specifier(res: &ConfigFolder) -> &Url {
  &res.ende_json().specifier
}

pub fn discover_workspace_config_files<
  TSys: FsRead + FsMetadata + FsReadDir,
>(
  sys: &TSys,
  start: WorkspaceDiscoverStart,
  opts: &WorkspaceDiscoverOptions,
) -> Result<ConfigFileDiscovery, WorkspaceDiscoverError> {
  match start {
    WorkspaceDiscoverStart::Paths(dirs) => match dirs.len() {
      0 => Ok(ConfigFileDiscovery::None {
        maybe_vendor_dir: resolve_vendor_dir(
          None,
          opts.maybe_vendor_override.as_ref(),
        ),
      }),
      1 => {
        let dir = &dirs[0];
        let start = DirOrConfigFile::Dir(dir);
        discover_workspace_config_files_for_single_dir(sys, start, opts, None)
      }
      _ => {
        let mut checked = HashSet::default();
        let mut final_workspace = ConfigFileDiscovery::None {
          maybe_vendor_dir: resolve_vendor_dir(
            None,
            opts.maybe_vendor_override.as_ref(),
          ),
        };
        for dir in dirs {
          let workspace = discover_workspace_config_files_for_single_dir(
            sys,
            DirOrConfigFile::Dir(dir),
            opts,
            Some(&mut checked),
          )?;
          if let Some(root_config_specifier) = workspace.root_config_specifier()
          {
            if let Some(final_workspace_config_specifier) =
              final_workspace.root_config_specifier()
            {
              return Err(WorkspaceDiscoverError(
                WorkspaceDiscoverErrorKind::MultipleWorkspaces {
                  base_workspace_url: final_workspace_config_specifier
                    .into_owned(),
                  other_workspace_url: root_config_specifier.into_owned(),
                }
                .into(),
              ));
            }
            final_workspace = workspace;
          }
        }
        Ok(final_workspace)
      }
    },
    WorkspaceDiscoverStart::ConfigFile(file) => {
      let start = DirOrConfigFile::ConfigFile(file);
      discover_workspace_config_files_for_single_dir(sys, start, opts, None)
    }
  }
}

#[derive(Debug, Clone, Copy)]
enum DirOrConfigFile<'a> {
  Dir(&'a Path),
  ConfigFile(&'a Path),
}

fn discover_workspace_config_files_for_single_dir<
  TSys: FsRead + FsMetadata + FsReadDir,
>(
  sys: &TSys,
  start: DirOrConfigFile,
  opts: &WorkspaceDiscoverOptions,
  checked: Option<&mut HashSet<PathBuf>>,
) -> Result<ConfigFileDiscovery, WorkspaceDiscoverError> {
  let discovery = discover_workspace_config_files_for_single_dir_inner(
    sys, start, opts, checked,
  )?;
  // (Ende only.) A config named with --config is the user's choice of root;
  // discovery from a folder may settle below an ancestor whose rules then
  // wouldn't apply.
  if let DirOrConfigFile::Dir(_) = start
    && let ConfigFileDiscovery::Workspace { workspace } = &discovery
  {
    check_ancestor_rules(sys, workspace, opts)?;
  }
  Ok(discovery)
}

/// (Ende only.) Why the `isolate` rules or `extensions` of an ancestor's
/// config would be skipped for a discovered workspace (see
/// [`check_ancestor_rules`]).
#[derive(Debug, Clone)]
pub(crate) struct SkippedRules {
  ancestor_config: Url,
  keys: &'static str,
  workspace_dir: Url,
  workspace_config: String,
  reason: String,
  fix: String,
}

/// (Ende only.) Errors when the config of a folder above `workspace`'s root
/// declares `isolate` rules or `extensions` for code in it that discovery
/// settled below (a nested `"workspace"` key, or upstream's "not a member"
/// fallback), so they would silently not apply:
///
/// - its workspace lists a member that is, holds or lies inside
///   `workspace`'s root, and it declares either key; or
/// - one of its `isolate` folder rules lies strictly inside `workspace`'s
///   root.
///
/// The walk runs once per workspace (see `WorkspaceCachedValues`).
fn check_ancestor_rules<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  workspace: &Workspace,
  opts: &WorkspaceDiscoverOptions,
) -> Result<(), WorkspaceDiscoverError> {
  let found = workspace
    .cached
    .skipped_rules
    .get_or_init(|| find_skipped_rules(sys, workspace, opts));
  match found {
    Some(skipped) => Err(
      WorkspaceDiscoverErrorKind::AncestorRulesSkipped {
        ancestor_config: skipped.ancestor_config.clone(),
        keys: skipped.keys,
        workspace_dir: skipped.workspace_dir.clone(),
        workspace_config: skipped.workspace_config.clone(),
        reason: skipped.reason.clone(),
        fix: skipped.fix.clone(),
      }
      .into(),
    ),
    None => Ok(()),
  }
}

/// (Ende only.) See [`check_ancestor_rules`]. Ancestor configs are found as
/// upstream's discovery finds configs, through its cache. Only an ancestor
/// that declares `isolate` or `extensions` is looked at further: plain-path
/// members are compared by URL without loading them (so nothing is
/// printed about one that is gone), and glob members are matched by
/// upstream's own pattern collection. An ancestor whose config can't be
/// read or parsed, or whose globs don't resolve, is skipped.
fn find_skipped_rules<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  workspace: &Workspace,
  opts: &WorkspaceDiscoverOptions,
) -> Option<SkippedRules> {
  let config_file_names =
    ConfigFile::resolve_config_file_names(opts.additional_config_file_names);
  let workspace_dir: &Url = workspace.root_dir_url();
  let workspace_config = workspace.root_ende_json();
  // The configs whose "workspace" key stops discovery below an ancestor.
  let mut stops: Vec<Url> = workspace_config
    .filter(|config| config.json.workspace.is_some())
    .map(|config| config.specifier.clone())
    .into_iter()
    .collect();
  for ancestor in workspace.root_dir_path().ancestors().skip(1) {
    let Ok(Some(config)) = ConfigFile::maybe_find_in_folder(
      sys,
      opts.ende_json_cache,
      ancestor,
      &config_file_names,
    ) else {
      continue;
    };
    let has_workspace = config.json.workspace.is_some();
    let Some(keys) = rules_keys(&config) else {
      if has_workspace {
        stops.push(config.specifier.clone());
      }
      continue;
    };
    if let Some((reason, from_rule)) =
      skip_reason(sys, &config, workspace_dir, opts)
    {
      let root_path = url_to_file_path(&config.specifier)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| config.specifier.to_string());
      let mut fix = if !stops.is_empty() {
        format!(
          "Remove the \"workspace\" key from {} and list those folders, with the members they listed, in the \"workspace\" of {}, or pass --config {root_path}.",
          stops
            .iter()
            .map(|url| url.as_str())
            .collect::<Vec<_>>()
            .join(", "),
          config.specifier,
        )
      } else if has_workspace {
        format!(
          "List {workspace_dir} in the \"workspace\" of {}, or pass --config {root_path}.",
          config.specifier,
        )
      } else {
        format!("Pass --config {root_path}.")
      };
      if from_rule {
        fix.push_str(&run_on_its_own(workspace_config));
      }
      return Some(SkippedRules {
        ancestor_config: config.specifier.clone(),
        keys,
        workspace_dir: workspace_dir.clone(),
        workspace_config: workspace_config
          .map(|config| config.specifier.to_string())
          .unwrap_or_else(|| workspace_dir.to_string()),
        reason,
        fix,
      });
    }
    if has_workspace {
      stops.push(config.specifier.clone());
    }
  }
  None
}

/// (Ende only.) Which of `isolate` and `extensions` `config` declares, as
/// the error names them.
fn rules_keys(config: &ConfigFileRc) -> Option<&'static str> {
  match (
    config.json.isolate.is_some(),
    config.json.extensions.is_some(),
  ) {
    (true, true) => Some("\"isolate\" and \"extensions\""),
    (true, false) => Some("\"isolate\""),
    (false, true) => Some("\"extensions\""),
    (false, false) => None,
  }
}

/// (Ende only.) Why the rules of `config`, a config above `dir`, cover code
/// in `dir` (see [`check_ancestor_rules`]), and whether the reason is one of
/// its folder rules.
fn skip_reason<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  config: &ConfigFileRc,
  dir: &Url,
  opts: &WorkspaceDiscoverOptions,
) -> Option<(String, bool)> {
  let folder = ConfigFolder(config.clone());
  if let Some(reason) =
    rule_inside(config.json.isolate.as_ref(), &folder.folder_url(), dir)
  {
    return Some((reason, true));
  }
  if !folder.has_workspace_members() {
    return None;
  }
  member_overlapping(sys, &folder, dir, opts).map(|reason| (reason, false))
}

/// (Ende only.) A folder a rule reaches into may be a project of its own:
/// naming its own config is the explicit way to run it without the rules.
fn run_on_its_own(workspace_config: Option<&ConfigFileRc>) -> String {
  workspace_config
    .and_then(|config| url_to_file_path(&config.specifier).ok())
    .map(|own| {
      format!(
        " To run it on its own, without those rules, pass --config {}.",
        own.display()
      )
    })
    .unwrap_or_default()
}

/// (Ende only.) Errors when the folder the user is in was entered through a
/// link, and the config of a folder only that path passes through declares
/// `isolate` rules or `extensions` for code in it (see
/// [`check_ancestor_rules`] for when they do). Discovery starts from the
/// real path (`start`), so it never sees those configs.
///
/// `logical_start` is `start` as the user reached it (from the shell's
/// `$PWD`). Its ancestors that resolve to a folder discovery looked in (an
/// ancestor of `start`) were already looked at, by discovery and
/// [`check_ancestor_rules`]; only the others are. Nothing is discovered
/// again. Windows has no `$PWD` convention (and junctions stay as written
/// in the current directory), and the LSP has no shell, so neither passes a
/// logical start.
pub fn check_linked_start<
  TSys: FsRead + FsMetadata + FsReadDir + FsCanonicalize,
>(
  sys: &TSys,
  workspace: &Workspace,
  logical_start: &Path,
  start: &Path,
  opts: &WorkspaceDiscoverOptions,
) -> Result<(), WorkspaceDiscoverError> {
  // A file named on the command line (`ende fmt a.ts`): its folder.
  let (logical_start, start) = match sys.fs_is_dir_no_err(start) {
    true => (logical_start, start),
    false => match (logical_start.parent(), start.parent()) {
      (Some(logical), Some(real)) => (logical, real),
      _ => return Ok(()),
    },
  };
  // The folders discovery looked in, as they resolve: `start` may itself
  // pass through a link (`ende run link/main.ts`).
  let seen = start
    .ancestors()
    .filter_map(|ancestor| sys.fs_canonicalize(ancestor).ok())
    .collect::<Vec<_>>();
  let workspace_config = workspace.root_ende_json();
  let root = workspace_config.map(|_| {
    let root = workspace.root_dir_path();
    sys.fs_canonicalize(&root).unwrap_or(root)
  });
  let config_file_names =
    ConfigFile::resolve_config_file_names(opts.additional_config_file_names);
  // The highest folder of `logical_start` up to which the path is the real
  // one, as written and as it resolves: the link (or the folder in it).
  let mut link: Option<(&Path, PathBuf)> = None;
  // The folder the code is in: the workspace root, as reached.
  let mut dir = logical_start;
  let mut linked = false;
  for ancestor in logical_start.ancestors() {
    let real = sys.fs_canonicalize(ancestor).ok();
    if let Some(real) = real.filter(|real| seen.contains(real)) {
      if !linked {
        if root.as_ref().is_none_or(|root| real.starts_with(root)) {
          dir = ancestor;
        }
        link = Some((ancestor, real));
      }
      continue;
    }
    linked = true;
    let Some((link, target)) = &link else {
      return Ok(());
    };
    let Ok(Some(config)) = ConfigFile::maybe_find_in_folder(
      sys,
      opts.ende_json_cache,
      ancestor,
      &config_file_names,
    ) else {
      continue;
    };
    let Some(keys) = rules_keys(&config) else {
      continue;
    };
    let Ok(dir_url) = url_from_directory_path(dir) else {
      return Ok(());
    };
    if let Some((reason, from_rule)) = skip_reason(sys, &config, &dir_url, opts)
    {
      let mut fix = format!(
        "Put the folder itself at {} instead of a link to it (a link from {} to it keeps that path working).",
        link.display(),
        target.display(),
      );
      if from_rule {
        fix.push_str(&run_on_its_own(workspace_config));
      }
      return Err(
        WorkspaceDiscoverErrorKind::LinkedRulesSkipped {
          ancestor_config: config.specifier.clone(),
          keys,
          dir: dir_url,
          link: link.to_path_buf(),
          target: target.clone(),
          reason,
          fix,
        }
        .into(),
      );
    }
  }
  Ok(())
}

/// (Ende only.) The first `isolate` folder rule of the config in
/// `folder_url` that lies strictly inside `dir`, as the reason.
fn rule_inside(
  isolate: Option<&serde_json::Value>,
  folder_url: &Url,
  dir: &Url,
) -> Option<String> {
  let serde_json::Value::Object(rules) = isolate? else {
    return None;
  };
  rules.keys().find_map(|matcher| {
    if !(matcher.starts_with("./") || matcher.starts_with("../"))
      || !matcher.ends_with('/')
    {
      return None;
    }
    let rule = folder_url.join(matcher).ok()?;
    (is_within(&rule, dir) && !is_within(dir, &rule))
      .then(|| format!("its rule isolate[\"{matcher}\"] names a folder in it"))
  })
}

/// (Ende only.) The first workspace member of `folder`'s config that is or
/// lies inside `dir`, or that holds `dir` and claims it (see [`claims`]),
/// as the reason.
fn member_overlapping<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  folder: &ConfigFolder,
  dir: &Url,
  opts: &WorkspaceDiscoverOptions,
) -> Option<String> {
  workspace_members(sys, folder.ende_json(), opts)
    .into_iter()
    .find(|(_, member)| {
      is_within(member, dir)
        || (is_within(dir, member) && claims(sys, member, dir, opts))
    })
    .map(|(listed, _)| format!("it lists {listed} as a workspace member"))
}

/// (Ende only.) Whether the folder `member`, which holds `dir`, claims it
/// through nested workspaces: its config's `"workspace"` lists `dir` or a
/// folder inside it, or a folder between them that claims it in turn. A folder with its own
/// config that no workspace lists (examples, a sample workspace) isn't
/// claimed.
fn claims<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  member: &Url,
  dir: &Url,
  opts: &WorkspaceDiscoverOptions,
) -> bool {
  let config_file_names =
    ConfigFile::resolve_config_file_names(opts.additional_config_file_names);
  let Ok(path) = url_to_file_path(member) else {
    return false;
  };
  let Ok(Some(config)) = ConfigFile::maybe_find_in_folder(
    sys,
    opts.ende_json_cache,
    &path,
    &config_file_names,
  ) else {
    return false;
  };
  workspace_members(sys, &config, opts)
    .iter()
    .any(|(_, next)| {
      // `dir` itself, or a folder inside it
      is_within(next, dir)
        || (is_within(dir, next)
          // strictly deeper each time, so this ends
          && is_within(next, member)
          && !is_within(member, next)
          && claims(sys, next, dir, opts))
    })
}

/// (Ende only.) The workspace members `config` lists, each as listed and
/// as a folder URL: plain paths are joined without loading them (so
/// nothing is printed about one that is gone), and globs (with `!`
/// negations) are matched by upstream's own pattern collection, as
/// `resolve_workspace_for_config_folder` splits them. Empty when it has no
/// `"workspace"` or its globs don't resolve.
fn workspace_members<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  config: &ConfigFileRc,
  opts: &WorkspaceDiscoverOptions,
) -> Vec<(String, Url)> {
  let Ok(Some(workspace_config)) = config.to_workspace_config() else {
    return Vec::new();
  };
  let folder_url = url_parent(&config.specifier);
  let (pattern_members, path_members): (Vec<_>, Vec<_>) = workspace_config
    .members
    .iter()
    .partition(|member| is_glob_pattern(member) || member.starts_with('!'));
  let mut members = path_members
    .into_iter()
    .filter_map(|raw_member| {
      let member = folder_url.join(&ensure_trailing_slash(raw_member)).ok()?;
      Some((format!("\"{raw_member}\""), member))
    })
    .collect::<Vec<_>>();
  if !pattern_members.is_empty() {
    let maybe_vendor_dir = resolve_vendor_dir(
      Some(config.as_ref()),
      opts.maybe_vendor_override.as_ref(),
    );
    let paths = collect_member_config_paths(
      sys,
      "Ende",
      pattern_members,
      &config.dir_path(),
      &MEMBER_CONFIG_FILE_NAMES,
      maybe_vendor_dir,
      &folder_url,
    )
    .unwrap_or_default();
    members.extend(paths.iter().filter_map(|path| {
      let member = url_from_directory_path(path.parent()?).ok()?;
      Some((format!("{member} (through a pattern)"), member))
    }));
  }
  members
}

/// (Ende only.) Whether the folder `inner` is `outer` or inside it, both
/// directory URLs. Case-insensitive where the file system usually is
/// (macOS, Windows), so a member listed as "./Member" is the folder
/// `member`; on a case-sensitive macOS volume that errs towards refusing.
fn is_within(inner: &Url, outer: &Url) -> bool {
  if cfg!(any(target_os = "macos", target_os = "windows")) {
    inner
      .as_str()
      .to_lowercase()
      .starts_with(&outer.as_str().to_lowercase())
  } else {
    inner.as_str().starts_with(outer.as_str())
  }
}

fn discover_workspace_config_files_for_single_dir_inner<
  TSys: FsRead + FsMetadata + FsReadDir,
>(
  sys: &TSys,
  start: DirOrConfigFile,
  opts: &WorkspaceDiscoverOptions,
  mut checked: Option<&mut HashSet<PathBuf>>,
) -> Result<ConfigFileDiscovery, WorkspaceDiscoverError> {
  fn strip_up_to_node_modules(path: &Path) -> PathBuf {
    path
      .components()
      .take_while(|component| match component {
        std::path::Component::Normal(name) => {
          name.to_string_lossy() != "node_modules"
        }
        _ => true,
      })
      .collect()
  }

  if opts.workspace_cache.is_some() {
    // it doesn't really make sense to use a workspace cache without config
    // caches because that would mean the configs might change between calls
    // causing strange behavior, so panic if someone does this
    assert!(
      opts.ende_json_cache.is_some(),
      "Using a workspace cache requires setting the ende.json cache"
    );
  }

  let start_dir: Option<&Path>;
  let mut first_config_folder_url: Option<Url> = None;
  let mut found_config_folders: HashMap<_, ConfigFolder> = HashMap::new();
  let config_file_names =
    ConfigFile::resolve_config_file_names(opts.additional_config_file_names);
  let load_config_folder = |folder_path: &Path| -> Result<_, ConfigReadError> {
    let maybe_config_file = ConfigFile::maybe_find_in_folder(
      sys,
      opts.ende_json_cache,
      folder_path,
      &config_file_names,
    )?;
    Ok(maybe_config_file.map(ConfigFolder))
  };
  match start {
    DirOrConfigFile::Dir(dir) => {
      start_dir = Some(dir);
    }
    DirOrConfigFile::ConfigFile(file) => {
      let specifier = url_from_file_path(file)?;
      let config_file = new_rc(
        ConfigFile::from_specifier(sys, specifier.clone())
          .map_err(ConfigReadError::EndeJsonRead)?,
      );

      // see what config would be loaded if we just specified the parent directory
      let natural_config_folder_result =
        load_config_folder(file.parent().unwrap());
      let matching_config_folder = match natural_config_folder_result {
        Ok(Some(natual_config_folder)) => {
          if natual_config_folder.ende_json().specifier == config_file.specifier
          {
            Some(natual_config_folder)
          } else {
            None
          }
        }
        Ok(None) | Err(_) => None,
      };

      let parent_dir_url = url_parent(&config_file.specifier);
      let config_folder = match matching_config_folder {
        Some(config_folder) => config_folder,
        None => {
          // when loading the directory we would have loaded something else, so
          // don't try to load a workspace and don't store this information in
          // the workspace cache
          let config_folder = ConfigFolder(config_file);

          if config_folder.has_workspace_members() {
            return handle_workspace_folder_with_members(
              sys,
              config_folder,
              Some(&parent_dir_url),
              opts,
              found_config_folders,
              &load_config_folder,
            );
          }

          let maybe_vendor_dir = resolve_vendor_dir(
            Some(config_folder.ende_json().as_ref()),
            opts.maybe_vendor_override.as_ref(),
          );
          let links = resolve_link_config_folders_with_auto(
            sys,
            &config_folder,
            &Default::default(),
            load_config_folder,
          )?;
          return Ok(ConfigFileDiscovery::Workspace {
            workspace: new_rc(Workspace::new(
              config_folder,
              Default::default(),
              links,
              maybe_vendor_dir,
            )),
          });
        }
      };

      if let Some(workspace_cache) = &opts.workspace_cache
        && let Some(workspace) = workspace_cache.get(&config_file.dir_path())
      {
        if cfg!(debug_assertions) {
          let expected_vendor_dir = resolve_vendor_dir(
            Some(config_folder.ende_json().as_ref()),
            opts.maybe_vendor_override.as_ref(),
          );
          debug_assert_eq!(
            expected_vendor_dir, workspace.vendor_dir,
            "should not be using a different vendor dir across calls"
          );
        }
        return Ok(ConfigFileDiscovery::Workspace {
          workspace: workspace.clone(),
        });
      }

      if config_folder.has_workspace_members() {
        return handle_workspace_folder_with_members(
          sys,
          config_folder,
          Some(&parent_dir_url),
          opts,
          found_config_folders,
          &load_config_folder,
        );
      }

      found_config_folders.insert(parent_dir_url.clone(), config_folder);
      first_config_folder_url = Some(parent_dir_url);
      // start searching for a workspace in the parent directory
      start_dir = file.parent().and_then(|p| p.parent());
    }
  }
  // do not auto-discover inside the node_modules folder (ex. when a
  // user is running something directly within there)
  let start_dir = start_dir.map(strip_up_to_node_modules);
  for current_dir in start_dir.iter().flat_map(|p| p.ancestors()) {
    if let Some(checked) = checked.as_mut()
      && !checked.insert(current_dir.to_path_buf())
    {
      // already visited here, so exit
      return Ok(ConfigFileDiscovery::None {
        maybe_vendor_dir: resolve_vendor_dir(
          None,
          opts.maybe_vendor_override.as_ref(),
        ),
      });
    }

    if let Some(workspace_with_members) = opts
      .workspace_cache
      .and_then(|c| c.get(current_dir))
      .filter(|w| w.config_folders.len() > 1)
    {
      if cfg!(debug_assertions) {
        let expected_vendor_dir = resolve_vendor_dir(
          workspace_with_members.root_ende_json().map(|d| d.as_ref()),
          opts.maybe_vendor_override.as_ref(),
        );
        debug_assert_eq!(
          expected_vendor_dir, workspace_with_members.vendor_dir,
          "should not be using a different vendor dir across calls"
        );
      }

      return handle_workspace_with_members(
        sys,
        workspace_with_members,
        first_config_folder_url.as_ref(),
        found_config_folders,
        opts,
        load_config_folder,
      );
    }

    let maybe_config_folder = load_config_folder(current_dir)?;
    let Some(root_config_folder) = maybe_config_folder else {
      continue;
    };
    if root_config_folder.has_workspace_members() {
      return handle_workspace_folder_with_members(
        sys,
        root_config_folder,
        first_config_folder_url.as_ref(),
        opts,
        found_config_folders,
        &load_config_folder,
      );
    }

    let config_folder_url = root_config_folder.folder_url();
    if first_config_folder_url.is_none() {
      if let Some(workspace_cache) = &opts.workspace_cache
        && let Some(workspace) = workspace_cache.get(current_dir)
      {
        if cfg!(debug_assertions) {
          let expected_vendor_dir = resolve_vendor_dir(
            Some(root_config_folder.ende_json().as_ref()),
            opts.maybe_vendor_override.as_ref(),
          );
          debug_assert_eq!(
            expected_vendor_dir, workspace.vendor_dir,
            "should not be using a different vendor dir across calls"
          );
        }
        return Ok(ConfigFileDiscovery::Workspace {
          workspace: workspace.clone(),
        });
      }

      first_config_folder_url = Some(config_folder_url.clone());
    }
    found_config_folders.insert(config_folder_url, root_config_folder);
  }

  if let Some(first_config_folder_url) = first_config_folder_url {
    let config_folder = found_config_folders
      .remove(&first_config_folder_url)
      .unwrap();
    let maybe_vendor_dir = resolve_vendor_dir(
      Some(config_folder.ende_json().as_ref()),
      opts.maybe_vendor_override.as_ref(),
    );
    let link = resolve_link_config_folders_with_auto(
      sys,
      &config_folder,
      &Default::default(),
      load_config_folder,
    )?;
    let workspace = new_rc(Workspace::new(
      config_folder,
      Default::default(),
      link,
      maybe_vendor_dir,
    ));
    if let Some(cache) = opts.workspace_cache {
      cache.set(workspace.root_dir_path(), workspace.clone());
    }
    Ok(ConfigFileDiscovery::Workspace { workspace })
  } else {
    Ok(ConfigFileDiscovery::None {
      maybe_vendor_dir: resolve_vendor_dir(
        None,
        opts.maybe_vendor_override.as_ref(),
      ),
    })
  }
}

fn handle_workspace_folder_with_members<
  TSys: FsRead + FsMetadata + FsReadDir,
>(
  sys: &TSys,
  root_config_folder: ConfigFolder,
  first_config_folder_url: Option<&Url>,
  opts: &WorkspaceDiscoverOptions<'_>,
  mut found_config_folders: HashMap<Url, ConfigFolder>,
  load_config_folder: &impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Result<ConfigFileDiscovery, WorkspaceDiscoverError> {
  let maybe_vendor_dir = resolve_vendor_dir(
    Some(root_config_folder.ende_json().as_ref()),
    opts.maybe_vendor_override.as_ref(),
  );
  let raw_root_workspace = resolve_workspace_for_config_folder(
    sys,
    root_config_folder,
    maybe_vendor_dir,
    &mut found_config_folders,
    load_config_folder,
  )?;
  let links = resolve_link_config_folders_with_auto(
    sys,
    &raw_root_workspace.root,
    &raw_root_workspace.members,
    load_config_folder,
  )?;
  let root_workspace = new_rc(Workspace::new(
    raw_root_workspace.root,
    raw_root_workspace.members,
    links,
    raw_root_workspace.vendor_dir,
  ));
  if let Some(cache) = opts.workspace_cache {
    cache.set(root_workspace.root_dir_path(), root_workspace.clone());
  }
  handle_workspace_with_members(
    sys,
    root_workspace,
    first_config_folder_url,
    found_config_folders,
    opts,
    load_config_folder,
  )
}

fn handle_workspace_with_members<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  root_workspace: WorkspaceRc,
  first_config_folder_url: Option<&Url>,
  mut found_config_folders: HashMap<Url, ConfigFolder>,
  opts: &WorkspaceDiscoverOptions,
  load_config_folder: impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Result<ConfigFileDiscovery, WorkspaceDiscoverError> {
  let is_root_ende_json_workspace = root_workspace
    .root_ende_json()
    .map(|d| d.json.workspace.is_some())
    .unwrap_or(false);
  // If the start config folder is not a member of the discovered workspace,
  // discard the parent workspace and resolve just the start config standalone.
  // For workspaces with an explicit "workspace" property we warn so the user
  // knows the parent config was ignored.
  if let Some(first_config_folder) = &first_config_folder_url
    && !root_workspace
      .config_folders
      .contains_key(*first_config_folder)
    && let Some(config_folder) =
      found_config_folders.remove(first_config_folder)
  {
    if is_root_ende_json_workspace {
      log::warn!(
        "Warning: config file {} is not a member of the workspace at {}. Ignoring the parent workspace config.",
        config_folder_config_specifier(&config_folder),
        root_workspace.root_dir_url(),
      );
    }
    let maybe_vendor_dir = resolve_vendor_dir(
      Some(config_folder.ende_json().as_ref()),
      opts.maybe_vendor_override.as_ref(),
    );
    let links = resolve_link_config_folders_with_auto(
      sys,
      &config_folder,
      &Default::default(),
      load_config_folder,
    )?;
    let workspace = new_rc(Workspace::new(
      config_folder,
      Default::default(),
      links,
      maybe_vendor_dir,
    ));
    if let Some(cache) = opts.workspace_cache {
      cache.set(workspace.root_dir_path(), workspace.clone());
    }
    return Ok(ConfigFileDiscovery::Workspace { workspace });
  }

  if is_root_ende_json_workspace {
    for (key, config_folder) in &found_config_folders {
      if !root_workspace.config_folders.contains_key(key) {
        return Err(
          WorkspaceDiscoverErrorKind::ConfigNotWorkspaceMember {
            workspace_url: (**root_workspace.root_dir_url()).clone(),
            config_url: config_folder_config_specifier(config_folder).clone(),
          }
          .into(),
        );
      }
    }
  }

  // ensure no duplicate names in ende configuration files
  let mut seen_names: HashMap<&str, &Url> =
    HashMap::with_capacity(root_workspace.config_folders.len() + 1);
  for ende_json in root_workspace.ende_jsons() {
    if let Some(name) = ende_json.json.name.as_deref() {
      if let Some(other_member_url) = seen_names.get(name) {
        return Err(
          ResolveWorkspaceMemberErrorKind::DuplicatePackageName {
            name: name.to_string(),
            ende_json_url: ende_json.specifier.clone(),
            other_ende_json_url: (*other_member_url).clone(),
          }
          .into_box()
          .into(),
        );
      } else {
        seen_names.insert(name, &ende_json.specifier);
      }
    }
  }

  Ok(ConfigFileDiscovery::Workspace {
    workspace: root_workspace,
  })
}

struct RawResolvedWorkspace {
  root: ConfigFolder,
  members: BTreeMap<UrlRc, ConfigFolder>,
  vendor_dir: Option<PathBuf>,
}

fn resolve_workspace_for_config_folder<
  TSys: FsRead + FsMetadata + FsReadDir,
>(
  sys: &TSys,
  root_config_folder: ConfigFolder,
  maybe_vendor_dir: Option<PathBuf>,
  found_config_folders: &mut HashMap<Url, ConfigFolder>,
  load_config_folder: impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Result<RawResolvedWorkspace, WorkspaceDiscoverError> {
  let mut final_members = BTreeMap::new();
  let root_config_file_directory_url = root_config_folder.folder_url();
  let resolve_member_url =
    |raw_member: &str| -> Result<Url, ResolveWorkspaceMemberError> {
      let member = ensure_trailing_slash(raw_member);
      let member_dir_url = root_config_file_directory_url
        .join(&member)
        .map_err(|err| {
          ResolveWorkspaceMemberErrorKind::InvalidMember {
            base: root_config_folder.folder_url(),
            member: raw_member.to_owned(),
            source: err,
          }
          .into_box()
        })?;
      Ok(member_dir_url)
    };
  let validate_member_url_is_descendant =
    |member_dir_url: &Url| -> Result<(), ResolveWorkspaceMemberError> {
      if !member_dir_url
        .as_str()
        .starts_with(root_config_file_directory_url.as_str())
      {
        return Err(
          ResolveWorkspaceMemberErrorKind::NonDescendant {
            workspace_url: root_config_file_directory_url.clone(),
            member_url: member_dir_url.clone(),
          }
          .into_box(),
        );
      }
      Ok(())
    };
  let mut find_member_config_folder =
    |member_dir_url: &Url| -> Result<_, ResolveWorkspaceMemberError> {
      // try to find the config folder in memory from the configs we already
      // found on the file system
      if let Some(config_folder) = found_config_folders.remove(member_dir_url) {
        return Ok(config_folder);
      }

      let maybe_config_folder =
        load_config_folder(&url_to_file_path(member_dir_url)?)?;
      maybe_config_folder.ok_or_else(|| {
        // it's fine this doesn't use all the possible config file names
        // as this is only used to enhance the error message
        let dir_url = member_dir_url.as_str();
        if MEMBER_CONFIG_FILE_NAMES
          .iter()
          .any(|name| dir_url.ends_with(&format!("/{name}/")))
        {
          ResolveWorkspaceMemberErrorKind::NotFoundMaybeSpecifiedFile {
            dir_url: member_dir_url.clone(),
          }
          .into_box()
        } else {
          ResolveWorkspaceMemberErrorKind::NotFound {
            dir_url: member_dir_url.clone(),
          }
          .into_box()
        }
      })
    };

  // (Ende only.) The body is `collect_member_config_paths`, which
  // `find_skipped_rules` shares.
  #[allow(
    clippy::result_large_err,
    reason = "WorkspaceDiscoverErrorKind is large by design"
  )]
  let collect_member_config_folders =
    |kind: &'static str,
     pattern_members: Vec<&String>,
     dir_path: &Path,
     config_file_names: &'static [&'static str]|
     -> Result<Vec<PathBuf>, WorkspaceDiscoverErrorKind> {
      collect_member_config_paths(
        sys,
        kind,
        pattern_members,
        dir_path,
        config_file_names,
        maybe_vendor_dir.clone(),
        &root_config_file_directory_url,
      )
    };

  let ende_json = root_config_folder.ende_json();
  if let Some(workspace_config) = ende_json.to_workspace_config()? {
    let (pattern_members, path_members): (Vec<_>, Vec<_>) = workspace_config
      .members
      .iter()
      .partition(|member| is_glob_pattern(member) || member.starts_with('!'));

    // Ende workspaces can discover wildcard members that use any of the
    // config file names (`ende.json(c)`, deprecated `deno.json(c)`).
    let ende_json_paths = collect_member_config_folders(
      "Ende",
      pattern_members,
      &ende_json.dir_path(),
      &MEMBER_CONFIG_FILE_NAMES,
    )?;

    let mut member_dir_urls =
      IndexSet::with_capacity(path_members.len() + ende_json_paths.len());
    for path_member in path_members {
      let member_dir_url = resolve_member_url(path_member)?;
      member_dir_urls.insert((path_member.clone(), member_dir_url));
    }
    for ende_json_path in ende_json_paths {
      let member_dir_url =
        url_from_directory_path(ende_json_path.parent().unwrap()).unwrap();
      member_dir_urls.insert((
        ende_json_path
          .parent()
          .unwrap()
          .to_string_lossy()
          .into_owned(),
        member_dir_url,
      ));
    }

    for (raw_member, member_dir_url) in member_dir_urls {
      if member_dir_url == root_config_file_directory_url {
        return Err(
          ResolveWorkspaceMemberErrorKind::InvalidSelfReference {
            member: raw_member.to_string(),
          }
          .into_box()
          .into(),
        );
      }
      validate_member_url_is_descendant(&member_dir_url)?;
      let member_config_folder =
        match find_member_config_folder(&member_dir_url) {
          Ok(folder) => folder,
          Err(err) => match err.into_kind() {
            ResolveWorkspaceMemberErrorKind::NotFound { dir_url }
              if !member_dir_exists(sys, &dir_url) =>
            {
              log::warn!(
                "Workspace member \"{}\" not found at {}. Skipping.",
                raw_member,
                dir_url,
              );
              continue;
            }
            other => return Err(other.into_box().into()),
          },
        };
      let previous_member = final_members
        .insert(new_rc(member_dir_url.clone()), member_config_folder);
      if previous_member.is_some() {
        return Err(
          ResolveWorkspaceMemberErrorKind::Duplicate {
            member: raw_member.to_string(),
          }
          .into_box()
          .into(),
        );
      }
    }
  }
  Ok(RawResolvedWorkspace {
    root: root_config_folder,
    members: final_members,
    vendor_dir: maybe_vendor_dir,
  })
}

/// The config files the glob (and `!` negation) workspace members of the
/// config in `dir_path` match. (Ende only: taken out of
/// `resolve_workspace_for_config_folder`, unchanged, to share it.)
#[allow(
  clippy::result_large_err,
  reason = "WorkspaceDiscoverErrorKind is large by design"
)]
fn collect_member_config_paths<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  kind: &'static str,
  pattern_members: Vec<&String>,
  dir_path: &Path,
  config_file_names: &'static [&'static str],
  maybe_vendor_dir: Option<PathBuf>,
  root_config_file_directory_url: &Url,
) -> Result<Vec<PathBuf>, WorkspaceDiscoverErrorKind> {
  let patterns = pattern_members
    .iter()
    .flat_map(|raw_member| {
      config_file_names.iter().map(|config_file_name| {
        PathOrPattern::from_relative(
          dir_path,
          &format!("{}{}", ensure_trailing_slash(raw_member), config_file_name),
        )
        .map_err(|err| {
          ResolveWorkspaceMemberErrorKind::MemberToPattern {
            kind,
            base: root_config_file_directory_url.clone(),
            member: raw_member.to_string(),
            source: err,
          }
          .into_box()
        })
      })
    })
    .collect::<Result<Vec<_>, _>>()?;

  let paths = if patterns.is_empty() {
    Vec::new()
  } else {
    FileCollector::new(|_| true)
      .ignore_git_folder()
      .ignore_node_modules()
      .set_vendor_folder(maybe_vendor_dir)
      .collect_file_patterns(
        sys,
        &FilePatterns {
          base: dir_path.to_path_buf(),
          include: Some(PathOrPatternSet::new(patterns)),
          exclude: PathOrPatternSet::new(Vec::new()),
        },
      )
  };

  Ok(paths)
}

fn member_dir_exists<TSys: FsMetadata>(sys: &TSys, dir_url: &Url) -> bool {
  let Ok(path) = url_to_file_path(dir_url) else {
    return false;
  };
  sys.fs_is_dir_no_err(&path)
}

fn resolve_link_config_folders<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  root_config_folder: &ConfigFolder,
  load_config_folder: impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Result<BTreeMap<UrlRc, ConfigFolder>, WorkspaceDiscoverError> {
  let workspace_ende_json = root_config_folder.ende_json();
  let Some(link_members) = workspace_ende_json.to_link_config()? else {
    return Ok(Default::default());
  };
  let root_config_file_directory_url = root_config_folder.folder_url();
  let resolve_link_dir_url =
    |raw_link: &str| -> Result<Url, WorkspaceDiscoverError> {
      let link = ensure_trailing_slash(raw_link);
      // support someone specifying an absolute path
      if (!cfg!(windows) && link.starts_with('/')
        || cfg!(windows) && link.chars().any(|c| c == '\\'))
        && let Ok(value) =
          deno_path_util::url_from_directory_path(Path::new(link.as_ref()))
      {
        return Ok(value);
      }
      let link_dir_url =
        root_config_file_directory_url.join(&link).map_err(|err| {
          WorkspaceDiscoverErrorKind::ResolveLink {
            base: root_config_file_directory_url.clone(),
            link: raw_link.to_owned(),
            source: err.into(),
          }
        })?;
      Ok(link_dir_url)
    };
  let (pattern_links, path_links): (Vec<_>, Vec<_>) = link_members
    .iter()
    .partition(|link| link_has_glob_chars(link));
  let mut link_dir_urls = Vec::with_capacity(link_members.len());
  for raw_member in path_links {
    link_dir_urls.push((raw_member.clone(), resolve_link_dir_url(raw_member)?));
  }
  if !pattern_links.is_empty() {
    let pattern_link_dir_urls = collect_link_config_folders(
      sys,
      pattern_links,
      &root_config_file_directory_url,
      &workspace_ende_json.dir_path(),
    )
    .map_err(|(link, err)| WorkspaceDiscoverErrorKind::ResolveLink {
      base: root_config_file_directory_url.clone(),
      link,
      source: err.into_box(),
    })?;
    link_dir_urls.extend(pattern_link_dir_urls);
  }

  let mut final_config_folders = BTreeMap::new();
  for (raw_member, link_dir_url) in link_dir_urls {
    let link_configs = resolve_link_member_config_folders(
      sys,
      &link_dir_url,
      &load_config_folder,
    )
    .map_err(|err| WorkspaceDiscoverErrorKind::ResolveLink {
      base: root_config_file_directory_url.clone(),
      link: raw_member.to_string(),
      source: err,
    })?;

    for link_config_url in link_configs.keys() {
      if *link_config_url.as_ref() == root_config_file_directory_url {
        return Err(WorkspaceDiscoverError(
          WorkspaceDiscoverErrorKind::ResolveLink {
            base: root_config_file_directory_url.clone(),
            link: raw_member.to_string(),
            source: ResolveWorkspaceLinkErrorKind::WorkspaceMemberNotAllowed
              .into_box(),
          }
          .into(),
        ));
      }
    }

    final_config_folders.extend(link_configs);
  }

  Ok(final_config_folders)
}

#[allow(
  clippy::result_large_err,
  reason = "ResolveWorkspaceLinkErrorKind is large by design"
)]
fn collect_link_config_folders<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  raw_links: Vec<&String>,
  root_config_file_directory_url: &Url,
  root_config_file_directory_path: &Path,
) -> Result<Vec<(String, Url)>, (String, ResolveWorkspaceLinkErrorKind)> {
  let pattern_entries = raw_links
    .into_iter()
    .flat_map(|raw_link| {
      MEMBER_CONFIG_FILE_NAMES
        .into_iter()
        .map(move |config_file_name| (raw_link, config_file_name))
    })
    .map(|(raw_link, config_file_name)| {
      let link =
        format!("{}{}", ensure_trailing_slash(raw_link), config_file_name);
      link_to_path_or_pattern(
        &link,
        raw_link,
        root_config_file_directory_url,
        root_config_file_directory_path,
      )
      .map(|pattern| (raw_link.clone(), pattern))
      .map_err(|err| (raw_link.clone(), err))
    })
    .collect::<Result<Vec<_>, _>>()?;
  let patterns = pattern_entries
    .iter()
    .map(|(_, pattern)| pattern.clone())
    .collect::<Vec<_>>();
  let config_paths = FileCollector::new(|_| true)
    .ignore_git_folder()
    .ignore_node_modules()
    .collect_file_patterns(
      sys,
      &FilePatterns {
        base: root_config_file_directory_path.to_path_buf(),
        include: Some(PathOrPatternSet::new(patterns)),
        exclude: PathOrPatternSet::new(Vec::new()),
      },
    );
  let mut link_dir_urls = Vec::with_capacity(config_paths.len());
  for config_path in config_paths {
    let raw_link = pattern_entries
      .iter()
      .find_map(|(raw_link, pattern)| {
        match pattern.matches_path(&config_path) {
          PathGlobMatch::Matched => Some(raw_link.clone()),
          PathGlobMatch::MatchedNegated | PathGlobMatch::NotMatched => None,
        }
      })
      .unwrap_or_else(|| config_path.display().to_string());
    if let Some(link_dir_path) = config_path.parent() {
      let link_dir_url =
        url_from_directory_path(link_dir_path).map_err(|err| {
          (raw_link.clone(), ResolveWorkspaceLinkErrorKind::from(err))
        })?;
      link_dir_urls.push((raw_link, link_dir_url));
    }
  }
  Ok(link_dir_urls)
}

#[allow(
  clippy::result_large_err,
  reason = "ResolveWorkspaceLinkErrorKind is large by design"
)]
fn link_to_path_or_pattern(
  link: &str,
  raw_link: &str,
  root_config_file_directory_url: &Url,
  root_config_file_directory_path: &Path,
) -> Result<PathOrPattern, ResolveWorkspaceLinkErrorKind> {
  if link.starts_with("file://") {
    let url =
      Url::parse(link).map_err(ResolveWorkspaceLinkErrorKind::InvalidLink)?;
    let path = url_to_file_path(&url)?;
    PathOrPattern::new(&path.to_string_lossy()).map_err(|source| {
      ResolveWorkspaceLinkErrorKind::LinkToPattern {
        base: root_config_file_directory_url.clone(),
        link: raw_link.to_string(),
        source,
      }
    })
  } else if Path::new(link).is_absolute() {
    PathOrPattern::new(link).map_err(|source| {
      ResolveWorkspaceLinkErrorKind::LinkToPattern {
        base: root_config_file_directory_url.clone(),
        link: raw_link.to_string(),
        source,
      }
    })
  } else {
    let (is_negated, link) = match link.strip_prefix('!') {
      Some(link) => (true, link),
      None => (false, link),
    };
    let has_glob_chars = link.chars().any(|c| matches!(c, '*' | '?'));
    let link_path =
      normalize_path(Cow::Owned(root_config_file_directory_path.join(link)));
    if is_negated && !has_glob_chars {
      return Ok(PathOrPattern::NegatedPath(link_path.into_owned()));
    }
    let link = if is_negated {
      Cow::Owned(format!("!{}", link_path.to_string_lossy()))
    } else {
      link_path.to_string_lossy()
    };
    PathOrPattern::new(&link).map_err(|source| {
      ResolveWorkspaceLinkErrorKind::LinkToPattern {
        base: root_config_file_directory_url.clone(),
        link: raw_link.to_string(),
        source,
      }
    })
  }
}

fn link_has_glob_chars(link: &str) -> bool {
  if link.starts_with("http://")
    || link.starts_with("https://")
    || link.starts_with("npm:")
    || link.starts_with("jsr:")
  {
    return false;
  }
  link.chars().any(|c| matches!(c, '*' | '?')) || link.starts_with('!')
}

fn resolve_link_member_config_folders<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  link_dir_url: &Url,
  load_config_folder: impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Result<BTreeMap<UrlRc, ConfigFolder>, ResolveWorkspaceLinkError> {
  let link_dir_path = url_to_file_path(link_dir_url)?;
  let maybe_config_folder = load_config_folder(&link_dir_path)?;
  let Some(config_folder) = maybe_config_folder else {
    return Err(
      ResolveWorkspaceLinkErrorKind::NotFound {
        dir_url: link_dir_url.clone(),
      }
      .into_box(),
    );
  };
  if config_folder.has_workspace_members() {
    let maybe_vendor_dir =
      resolve_vendor_dir(Some(config_folder.ende_json().as_ref()), None);
    let mut raw_workspace = resolve_workspace_for_config_folder(
      sys,
      config_folder,
      maybe_vendor_dir,
      &mut HashMap::new(),
      &load_config_folder,
    )
    .map_err(|err| ResolveWorkspaceLinkErrorKind::Workspace(Box::new(err)))?;
    raw_workspace
      .members
      .insert(new_rc(raw_workspace.root.folder_url()), raw_workspace.root);
    Ok(raw_workspace.members)
  } else {
    // attempt to find the root workspace directory
    for ancestor in link_dir_path.ancestors().skip(1) {
      let Ok(Some(config_folder)) = load_config_folder(ancestor) else {
        continue;
      };
      if config_folder.has_workspace_members() {
        let maybe_vendor_dir =
          resolve_vendor_dir(Some(config_folder.ende_json().as_ref()), None);
        let Ok(mut raw_workspace) = resolve_workspace_for_config_folder(
          sys,
          config_folder,
          maybe_vendor_dir,
          &mut HashMap::new(),
          &load_config_folder,
        ) else {
          continue;
        };
        if raw_workspace.members.contains_key(link_dir_url) {
          raw_workspace.members.insert(
            new_rc(raw_workspace.root.folder_url()),
            raw_workspace.root,
          );
          return Ok(raw_workspace.members);
        }
      }
    }
    Ok(BTreeMap::from([(
      new_rc(link_dir_url.clone()),
      config_folder,
    )]))
  }
}

/// (Ende only.) The folders linked to a workspace.
pub(crate) struct LinkConfigFolders {
  pub folders: BTreeMap<UrlRc, ConfigFolder>,
  /// Those the root's `links` names (directly, by a pattern, or as members
  /// of a linked workspace), apart from those found from import map paths.
  pub explicit: BTreeSet<UrlRc>,
}

/// Resolves links from a config folder and then additionally auto-discovers
/// external packages that are referenced by relative/absolute path in import
/// maps, registering them so that bare specifier imports made *from* those
/// external modules resolve against their own import map (issue #26764).
fn resolve_link_config_folders_with_auto<
  TSys: FsRead + FsMetadata + FsReadDir,
>(
  sys: &TSys,
  root_config_folder: &ConfigFolder,
  members: &BTreeMap<UrlRc, ConfigFolder>,
  load_config_folder: impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Result<LinkConfigFolders, WorkspaceDiscoverError> {
  let mut links =
    resolve_link_config_folders(sys, root_config_folder, &load_config_folder)?;
  let explicit = links.keys().cloned().collect();
  resolve_auto_link_config_folders(
    sys,
    root_config_folder,
    members,
    &mut links,
    &load_config_folder,
  );
  Ok(LinkConfigFolders {
    folders: links,
    explicit,
  })
}

/// Walks path-style import map entries to a fixpoint and registers the
/// governing `ende.json` of each external file as an (implicit) link, so its
/// `imports`/`scopes` become a referrer-scoped entry in the synthetic import
/// map. This is equivalent to the user manually listing those directories in
/// the `links` field, but discovered automatically.
fn resolve_auto_link_config_folders<TSys: FsRead + FsMetadata + FsReadDir>(
  sys: &TSys,
  root_config_folder: &ConfigFolder,
  members: &BTreeMap<UrlRc, ConfigFolder>,
  links: &mut BTreeMap<UrlRc, ConfigFolder>,
  load_config_folder: &impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) {
  // dirs that are already known and must not be (re)discovered as links: the
  // workspace root, its members, and explicit links.
  let mut visited: HashSet<Url> = HashSet::new();
  visited.insert(root_config_folder.folder_url());
  for key in members.keys().chain(links.keys()) {
    visited.insert((**key).clone());
  }

  // worklist of (import map dir, path-style import map values) still to scan
  let mut worklist: Vec<(Url, Vec<String>)> = Vec::new();
  enqueue_import_path_values(sys, root_config_folder, &mut worklist);
  for folder in members.values().chain(links.values()) {
    enqueue_import_path_values(sys, folder, &mut worklist);
  }

  while let Some((base_dir, values)) = worklist.pop() {
    for value in values {
      let Some(target_url) = import_value_target_url(&base_dir, &value) else {
        continue;
      };
      let Some(governing_dir) =
        find_governing_config_dir(&target_url, load_config_folder)
      else {
        continue;
      };
      if visited.contains(&governing_dir) {
        continue;
      }
      // expand via the same logic explicit links use, so a referenced
      // workspace member pulls in its sibling packages too
      let expanded = match resolve_link_member_config_folders(
        sys,
        &governing_dir,
        load_config_folder,
      ) {
        Ok(folders) => folders,
        Err(err) => {
          // not resolvable as a linkable package; skip and don't retry
          log::debug!(
            "Skipping auto-linked import map dir {}: {:#}",
            governing_dir,
            err
          );
          visited.insert(governing_dir);
          continue;
        }
      };
      for (dir_url, folder) in expanded {
        if visited.insert((*dir_url).clone()) {
          enqueue_import_path_values(sys, &folder, &mut worklist);
          links.insert(dir_url, folder);
        }
      }
    }
  }
}

fn enqueue_import_path_values<TSys: FsRead>(
  sys: &TSys,
  folder: &ConfigFolder,
  worklist: &mut Vec<(Url, Vec<String>)>,
) {
  let ende_json = folder.ende_json();
  // Resolve the import map, following an external `importMap` file if present.
  // Path entries resolve against the import map's own location: the ende.json
  // for inline maps, or the external file's directory otherwise.
  let map_value = match ende_json.to_import_map_value(sys) {
    Ok(Some((specifier, value))) => (url_parent(&specifier), value),
    Ok(None) => return,
    Err(err) => {
      log::debug!(
        "Skipping auto-link discovery for {}: {:#}",
        ende_json.specifier,
        err
      );
      return;
    }
  };
  let (base_dir, value) = map_value;
  let values = collect_import_path_values(&value);
  if !values.is_empty() {
    worklist.push((base_dir, values));
  }
}

/// Collects the path-style string values from an import map value's `imports`
/// and `scopes` maps.
fn collect_import_path_values(value: &serde_json::Value) -> Vec<String> {
  fn collect_from_map(
    map: &serde_json::Map<String, serde_json::Value>,
    out: &mut Vec<String>,
  ) {
    for value in map.values() {
      if let Some(s) = value.as_str() {
        out.push(s.to_string());
      }
    }
  }

  let mut out = Vec::new();
  let serde_json::Value::Object(obj) = value else {
    return out;
  };
  if let Some(serde_json::Value::Object(imports)) = obj.get("imports") {
    collect_from_map(imports, &mut out);
  }
  if let Some(serde_json::Value::Object(scopes)) = obj.get("scopes") {
    for scope_value in scopes.values() {
      if let serde_json::Value::Object(scope_imports) = scope_value {
        collect_from_map(scope_imports, &mut out);
      }
    }
  }
  out
}

/// Resolves an import map value to a target URL when it points at a path on
/// disk. Returns `None` for bare specifiers and non-file schemes (npm:, jsr:,
/// http(s):, node:, data:, ...).
fn import_value_target_url(base_dir: &Url, value: &str) -> Option<Url> {
  if value.starts_with("./")
    || value.starts_with("../")
    || value.starts_with('/')
  {
    base_dir.join(value).ok()
  } else if value.starts_with("file:") {
    Url::parse(value).ok()
  } else if cfg!(windows) && value.contains('\\') {
    // a Windows absolute path like `C:\pkg\mod.ts`; mirror the backslash
    // handling that `resolve_link_dir_url` applies to explicit links
    url_from_file_path(Path::new(value)).ok()
  } else {
    None
  }
}

/// Finds the directory of the nearest `ende.json` that governs `target_url`,
/// walking up from the target's directory.
fn find_governing_config_dir(
  target_url: &Url,
  load_config_folder: &impl Fn(
    &Path,
  ) -> Result<Option<ConfigFolder>, ConfigReadError>,
) -> Option<Url> {
  let target_path = url_to_file_path(target_url).ok()?;
  let start_dir = if target_url.path().ends_with('/') {
    target_path
  } else {
    target_path.parent()?.to_path_buf()
  };
  for ancestor in start_dir.ancestors() {
    if let Ok(Some(folder)) = load_config_folder(ancestor) {
      return Some(folder.folder_url());
    }
  }
  None
}

fn resolve_vendor_dir(
  maybe_ende_json: Option<&ConfigFile>,
  maybe_vendor_override: Option<&VendorEnablement>,
) -> Option<PathBuf> {
  if let Some(vendor_folder_override) = maybe_vendor_override {
    match vendor_folder_override {
      VendorEnablement::Disable => None,
      VendorEnablement::Enable { cwd } => match maybe_ende_json {
        Some(c) => Some(c.dir_path().join("vendor")),
        None => Some(cwd.join("vendor")),
      },
    }
  } else {
    let ende_json = maybe_ende_json?;
    if ende_json.vendor() == Some(true) {
      Some(ende_json.dir_path().join("vendor"))
    } else {
      None
    }
  }
}

fn ensure_trailing_slash(path: &str) -> Cow<'_, str> {
  if !path.ends_with('/') {
    Cow::Owned(format!("{}/", path))
  } else {
    Cow::Borrowed(path)
  }
}
