// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::path::Path;
use std::path::PathBuf;

use sys_traits::EnvCacheDir;
use sys_traits::EnvCurrentDir;
use sys_traits::EnvHomeDir;
use sys_traits::EnvVar;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EndeDirResolutionError {
  #[error(
    "Could not resolve global Ende cache directory. Please make sure that either the ENDE_DIR environment variable is set or the cache directory is available."
  )]
  NoCacheOrHomeDir,
  #[error(
    "Could not resolve global Ende cache directory because the current working directory could not be resolved. Please set the ENDE_DIR environment variable and ensure it is pointing at an absolute path."
  )]
  FailedCwd {
    #[source]
    source: std::io::Error,
  },
}

#[sys_traits::auto_impl]
pub trait ResolveEndeDirSys:
  EnvCacheDir + EnvHomeDir + EnvVar + EnvCurrentDir
{
}

pub struct ResolveEndeDirOptions<'a> {
  /// Optionally provide this as an optimization if
  /// you already have this value in order to potentially
  /// skip the cwd sys call.
  pub maybe_initial_cwd: Option<&'a Path>,
  pub maybe_custom_root: Option<&'a Path>,
}

pub fn resolve_ende_dir<'a, Sys: ResolveEndeDirSys>(
  sys: &Sys,
  options: ResolveEndeDirOptions<'a>,
) -> Result<Cow<'a, Path>, EndeDirResolutionError> {
  let maybe_custom_root = options
    .maybe_custom_root
    .map(Cow::Borrowed)
    .or_else(|| ende_env::env_var_path(sys, "ENDE_DIR").map(Cow::Owned));
  let root = if let Some(root) = maybe_custom_root {
    root
  } else if let Some(xdg_cache_dir) = sys.env_var_path("XDG_CACHE_HOME") {
    Cow::Owned(xdg_cache_dir.join("ende"))
  } else if let Some(cache_dir) = sys.env_cache_dir() {
    // We use the OS cache dir because all files ende writes are cache files
    // Once that changes we need to start using different roots if ENDE_DIR
    // is not set, and keep a single one if it is.
    Cow::Owned(cache_dir.join("ende"))
  } else if let Some(home_dir) = sys.env_home_dir() {
    // fallback path
    Cow::Owned(home_dir.join(".ende"))
  } else {
    return Err(EndeDirResolutionError::NoCacheOrHomeDir);
  };
  let root = if root.is_absolute() {
    root
  } else {
    let cwd = match options.maybe_initial_cwd {
      Some(cwd) => Cow::Borrowed(cwd),
      None => Cow::Owned(
        // ok because we allow people providing the initial cwd
        // as an optimization here
        #[allow(
          clippy::disallowed_methods,
          reason = "fallback when cwd not provided"
        )]
        sys
          .env_current_dir()
          .map_err(|source| EndeDirResolutionError::FailedCwd { source })?,
      ),
    };

    Cow::Owned(cwd.join(root))
  };
  Ok(root)
}

/// (Ende only.) The per-user folders that are not caches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndeUserDirKind {
  /// Settings, such as the auth tokens file.
  Config,
  /// App data, such as `localStorage`.
  Data,
}

/// (Ende only.) Whose folders [`resolve_ende_user_dir`] picks: a parameter so
/// tests can check every platform's on any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UserDirPlatform {
  Windows,
  MacOs,
  Other,
}

impl UserDirPlatform {
  fn current() -> Self {
    if cfg!(windows) {
      Self::Windows
    } else if cfg!(target_os = "macos") {
      Self::MacOs
    } else {
      Self::Other
    }
  }
}

/// (Ende only.) Ende's per-user config or data folder. `ENDE_DIR` names the
/// cache folder only, so it doesn't move these; clearing the cache leaves
/// them alone. An absolute `XDG_CONFIG_HOME` or `XDG_DATA_HOME` wins on every
/// platform, as `XDG_CACHE_HOME` does for the cache. Otherwise, under the
/// platform's folder: `%LOCALAPPDATA%\ende-config` and
/// `%LOCALAPPDATA%\ende-data` on Windows (out of the roaming profile, and
/// beside the cache folder, `%LOCALAPPDATA%\ende`, not in it, so `ende clean`
/// leaves them alone), `~/Library/Application Support/ende` on macOS (both
/// kinds), and `~/.config/ende` or `~/.local/share/ende` elsewhere. `None`
/// when there's no home folder to put it in.
pub fn resolve_ende_user_dir(
  sys: &(impl EnvHomeDir + EnvVar),
  kind: EndeUserDirKind,
) -> Option<PathBuf> {
  resolve_ende_user_dir_for(sys, kind, UserDirPlatform::current())
}

fn resolve_ende_user_dir_for(
  sys: &(impl EnvHomeDir + EnvVar),
  kind: EndeUserDirKind,
  platform: UserDirPlatform,
) -> Option<PathBuf> {
  let xdg = match kind {
    EndeUserDirKind::Config => "XDG_CONFIG_HOME",
    EndeUserDirKind::Data => "XDG_DATA_HOME",
  };
  if let Some(dir) = sys.env_var_path(xdg).filter(|dir| dir.is_absolute()) {
    return Some(dir.join("ende"));
  }
  match platform {
    UserDirPlatform::Windows => {
      let local = sys
        .env_var_path("LOCALAPPDATA")
        .filter(|dir| dir.is_absolute())
        .or_else(|| {
          sys
            .env_home_dir()
            .map(|home| home.join("AppData").join("Local"))
        })?;
      Some(local.join(match kind {
        EndeUserDirKind::Config => "ende-config",
        EndeUserDirKind::Data => "ende-data",
      }))
    }
    UserDirPlatform::MacOs => Some(
      sys
        .env_home_dir()?
        .join("Library")
        .join("Application Support")
        .join("ende"),
    ),
    UserDirPlatform::Other => {
      let home = sys.env_home_dir()?;
      let base = match kind {
        EndeUserDirKind::Config => home.join(".config"),
        EndeUserDirKind::Data => home.join(".local").join("share"),
      };
      Some(base.join("ende"))
    }
  }
}

#[cfg(test)]
mod test {
  use std::collections::HashMap;
  use std::ffi::OsStr;
  use std::ffi::OsString;
  use std::path::PathBuf;

  use super::*;

  #[derive(Default)]
  struct FakeSys {
    envs: HashMap<OsString, OsString>,
    cache_dir: Option<PathBuf>,
    home_dir: Option<PathBuf>,
  }

  impl sys_traits::BaseEnvVar for FakeSys {
    fn base_env_var_os(&self, key: &OsStr) -> Option<OsString> {
      self.envs.get(key).cloned()
    }
  }

  impl EnvCacheDir for FakeSys {
    fn env_cache_dir(&self) -> Option<PathBuf> {
      self.cache_dir.clone()
    }
  }

  impl EnvHomeDir for FakeSys {
    fn env_home_dir(&self) -> Option<PathBuf> {
      self.home_dir.clone()
    }
  }

  impl EnvCurrentDir for FakeSys {
    fn env_current_dir(&self) -> std::io::Result<PathBuf> {
      Ok(PathBuf::from("/cwd"))
    }
  }

  fn resolve(sys: &FakeSys) -> PathBuf {
    resolve_ende_dir(
      sys,
      ResolveEndeDirOptions {
        maybe_initial_cwd: None,
        maybe_custom_root: None,
      },
    )
    .unwrap()
    .into_owned()
  }

  #[test]
  fn default_dir_names() {
    let mut sys = FakeSys {
      home_dir: Some(PathBuf::from("/home/user")),
      ..Default::default()
    };
    // falls back to the home directory
    assert_eq!(resolve(&sys), PathBuf::from("/home/user/.ende"));
    // prefers the OS cache directory
    sys.cache_dir = Some(PathBuf::from("/home/user/.cache"));
    assert_eq!(resolve(&sys), PathBuf::from("/home/user/.cache/ende"));
    // prefers XDG_CACHE_HOME
    sys
      .envs
      .insert("XDG_CACHE_HOME".into(), "/xdg/cache".into());
    assert_eq!(resolve(&sys), PathBuf::from("/xdg/cache/ende"));
    // (Ende only.) DENO_DIR belongs to the real Deno, so it is ignored
    sys.envs.insert("DENO_DIR".into(), "/deprecated".into());
    assert_eq!(resolve(&sys), PathBuf::from("/xdg/cache/ende"));
    // ENDE_DIR is used as-is
    sys.envs.insert("ENDE_DIR".into(), "/custom".into());
    assert_eq!(resolve(&sys), PathBuf::from("/custom"));
  }

  // (Ende only.) Every platform's folders, checked on whichever this is.
  #[test]
  fn user_dir_names() {
    use EndeUserDirKind::*;
    use UserDirPlatform::*;
    // Absolute on every platform.
    let root = PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" });
    let home = root.join("home");
    let mut sys = FakeSys {
      home_dir: Some(home.clone()),
      ..Default::default()
    };
    // ENDE_DIR moves only the cache
    sys.envs.insert("ENDE_DIR".into(), "/custom".into());
    // Windows: beside the cache folder (`%LOCALAPPDATA%\ende`), not in it,
    // and not in the roaming profile (`%APPDATA%`)
    sys
      .envs
      .insert("APPDATA".into(), root.join("roaming").into());
    let local = home.join("AppData").join("Local");
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Config, Windows),
      Some(local.join("ende-config"))
    );
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, Windows),
      Some(local.join("ende-data"))
    );
    // a relative LOCALAPPDATA isn't used; an absolute one is
    sys.envs.insert("LOCALAPPDATA".into(), "relative".into());
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Config, Windows),
      Some(local.join("ende-config"))
    );
    let local = root.join("local");
    sys.envs.insert("LOCALAPPDATA".into(), local.clone().into());
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Config, Windows),
      Some(local.join("ende-config"))
    );
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, Windows),
      Some(local.join("ende-data"))
    );
    // macOS
    let support = home.join("Library").join("Application Support");
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Config, MacOs),
      Some(support.join("ende"))
    );
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, MacOs),
      Some(support.join("ende"))
    );
    // elsewhere
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Config, Other),
      Some(home.join(".config").join("ende"))
    );
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, Other),
      Some(home.join(".local").join("share").join("ende"))
    );
    // this platform's
    for kind in [Config, Data] {
      assert_eq!(
        resolve_ende_user_dir(&sys, kind),
        resolve_ende_user_dir_for(&sys, kind, UserDirPlatform::current())
      );
    }
    // an absolute XDG folder wins on every platform; a relative one doesn't
    let xdg = root.join("xdg");
    sys
      .envs
      .insert("XDG_CONFIG_HOME".into(), xdg.join("config").into());
    sys.envs.insert("XDG_DATA_HOME".into(), "relative".into());
    for platform in [Windows, MacOs, Other] {
      assert_eq!(
        resolve_ende_user_dir_for(&sys, Config, platform),
        Some(xdg.join("config").join("ende"))
      );
    }
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, Windows),
      Some(local.join("ende-data"))
    );
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, MacOs),
      Some(support.join("ende"))
    );
    assert_eq!(
      resolve_ende_user_dir_for(&sys, Data, Other),
      Some(home.join(".local").join("share").join("ende"))
    );
    // no home folder, no XDG folder
    for platform in [Windows, MacOs, Other] {
      assert_eq!(
        resolve_ende_user_dir_for(&FakeSys::default(), Data, platform),
        None
      );
    }
  }
}
