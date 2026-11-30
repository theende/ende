// Copyright 2018-2026 the Deno authors. MIT license.

use std::io::IsTerminal;
use std::io::Read;

use ende_core::anyhow;
use ende_core::anyhow::Context;
use ende_core::anyhow::bail;
use ende_core::error::AnyError;

pub enum AuthMethod {
  Interactive,
  Token(String),
  Oidc(OidcConfig),
}

pub struct OidcConfig {
  pub url: String,
  pub token: String,
}

pub(crate) fn is_gha() -> bool {
  std::env::var("GITHUB_ACTIONS").unwrap_or_default() == "true"
}

pub(crate) fn gha_oidc_token() -> Option<String> {
  std::env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN")
    .ok()
    .filter(|s| !s.is_empty())
}

fn get_gh_oidc_env_vars() -> Option<Result<(String, String), AnyError>> {
  if std::env::var("GITHUB_ACTIONS").unwrap_or_default() == "true" {
    let url = std::env::var("ACTIONS_ID_TOKEN_REQUEST_URL");
    let token = std::env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN");
    match (url, token) {
      (Ok(url), Ok(token)) => Some(Ok((url, token))),
      (Err(_), Err(_)) => Some(Err(anyhow::anyhow!(
        "No means to authenticate. Pass a token with --token-file <PATH>, --token - (stdin) or ENDE_PUBLISH_TOKEN, or enable tokenless publishing from GitHub Actions using OIDC (give the job the `id-token: write` permission)."
      ))),
      _ => None,
    }
  } else {
    None
  }
}

/// (Ende only.) The token from `--token-file`, `--token -` (stdin), then
/// `--token <TOKEN>`, then `ENDE_PUBLISH_TOKEN`. A token given on the command
/// line can be read by other processes (`ps`), so that gets a warning. No
/// message here includes a token.
fn resolve_token(
  maybe_token: Option<String>,
  maybe_token_file: Option<String>,
) -> Result<Option<String>, AnyError> {
  fn non_empty(token: String, source: &str) -> Result<String, AnyError> {
    let token = token.trim();
    if token.is_empty() {
      bail!("No token in {source}.");
    }
    Ok(token.to_string())
  }

  /// One token: a file or stdin with several lines is a mistake to say.
  fn one_token(text: String, source: &str) -> Result<String, AnyError> {
    let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    if lines > 1 {
      bail!("Expected one token in {source}, found {lines} lines.");
    }
    non_empty(text, source)
  }

  if let Some(path) = maybe_token_file {
    let token = std::fs::read_to_string(&path)
      .with_context(|| format!("Failed reading the token file {path}"))?;
    #[cfg(unix)]
    if let Ok(metadata) = std::fs::metadata(&path) {
      use std::os::unix::fs::PermissionsExt;
      if metadata.permissions().mode() & 0o077 != 0 {
        log::warn!(
          "{} Other users can read the token file {path}. Make it private with `chmod 600 \"{path}\"`.",
          crate::colors::yellow("Warning"),
        );
      }
    }
    return one_token(token, &format!("the token file {path}")).map(Some);
  }
  match maybe_token.as_deref() {
    Some("-") => {
      if std::io::stdin().is_terminal() {
        return Err(crate::args::usage_error(
          "--token - reads the token from stdin, but stdin is a terminal. Pipe it in (`ende publish --token - < token.txt`), or use --token-file <PATH>.",
        ));
      }
      let mut token = String::new();
      std::io::stdin()
        .read_to_string(&mut token)
        .context("Failed reading the token from stdin")?;
      return one_token(token, "stdin").map(Some);
    }
    Some(token) => {
      let token = non_empty(token.to_string(), "--token")?;
      log::warn!(
        "{} Other processes on this machine can read the value of --token. Use --token-file <PATH>, --token - (stdin) or ENDE_PUBLISH_TOKEN instead.",
        crate::colors::yellow("Warning"),
      );
      return Ok(Some(token));
    }
    None => {}
  }
  Ok(
    ende_env::var("ENDE_PUBLISH_TOKEN")
      .ok()
      .filter(|token| !token.trim().is_empty())
      .map(|token| token.trim().to_string()),
  )
}

pub fn get_auth_method(
  maybe_token: Option<String>,
  maybe_token_file: Option<String>,
  dry_run: bool,
) -> Result<AuthMethod, AnyError> {
  // (Ende only.) Read first, so a bad --token-file or --token - fails a dry
  // run too.
  let maybe_token = resolve_token(maybe_token, maybe_token_file)?;
  if dry_run {
    // We don't authenticate in dry-run mode.
    return Ok(AuthMethod::Interactive);
  }

  if let Some(token) = maybe_token {
    return Ok(AuthMethod::Token(token));
  }

  match get_gh_oidc_env_vars() {
    Some(Ok((url, token))) => Ok(AuthMethod::Oidc(OidcConfig { url, token })),
    Some(Err(err)) => Err(err),
    None if std::io::stdin().is_terminal() => Ok(AuthMethod::Interactive),
    None => {
      bail!(
        "No means to authenticate. Pass a token with --token-file <PATH>, --token - (stdin) or ENDE_PUBLISH_TOKEN."
      )
    }
  }
}

/// (Ende only.) A token isn't sent in the clear, except to this machine;
/// and a registry other than jsr.io is named before anything is sent.
pub fn check_registry_url(dry_run: bool) -> Result<(), AnyError> {
  let url = crate::args::jsr_url();
  let host = url.host_str().unwrap_or_default();
  let loopback = match url.host() {
    Some(ende_core::url::Host::Domain(domain)) => {
      domain.eq_ignore_ascii_case("localhost")
    }
    Some(ende_core::url::Host::Ipv4(ip)) => ip.is_loopback(),
    Some(ende_core::url::Host::Ipv6(ip)) => ip.is_loopback(),
    None => false,
  };
  if host != "jsr.io" {
    let host = match url.port() {
      Some(port) => format!("{host}:{port}"),
      None => host.to_string(),
    };
    log::info!("Registry: {host} (from JSR_URL), not jsr.io");
  }
  // A dry run sends nothing.
  if !dry_run && url.scheme() != "https" && !loopback {
    bail!(
      "JSR_URL is {url}, which isn't https, so ende publish won't send a token there. Use an https registry (http is allowed only on this machine)."
    );
  }
  Ok(())
}
