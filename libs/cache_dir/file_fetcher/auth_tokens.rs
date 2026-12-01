// Copyright 2018-2026 the Deno authors. MIT license.

use std::borrow::Cow;
use std::fmt;
use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;
use std::net::SocketAddr;
use std::str::FromStr;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use log::debug;
use log::error;
use sys_traits::EnvVar;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthTokenData {
  Bearer(String),
  Basic { username: String, password: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthToken {
  host: AuthDomain,
  token: AuthTokenData,
}

impl fmt::Display for AuthToken {
  fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
    match &self.token {
      AuthTokenData::Bearer(token) => write!(f, "Bearer {token}"),
      AuthTokenData::Basic { username, password } => {
        let credentials = format!("{username}:{password}");
        write!(f, "Basic {}", BASE64_STANDARD.encode(credentials))
      }
    }
  }
}

/// A structure which contains bearer tokens that can be used when sending
/// requests to websites, intended to authorize access to private resources
/// such as remote modules.
#[derive(Debug, Clone)]
pub struct AuthTokens(Vec<AuthToken>);

/// An authorization domain: an IP, a host, or (Ende only) a host's
/// subdomains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthDomain {
  Ip(IpAddr),
  IpPort(SocketAddr),
  /// (Ende only.) Exact match, no leading dot. May include a port.
  Host(Cow<'static, str>),
  /// (Ende only.) `*.{host}`: any subdomain of the host, at any depth, but
  /// not the host itself. Holds the host, which may include a port.
  Subdomains(Cow<'static, str>),
}

impl<T: ToString> From<T> for AuthDomain {
  fn from(value: T) -> Self {
    let s = value.to_string().to_lowercase();
    if let Ok(ip) = SocketAddr::from_str(&s) {
      return AuthDomain::IpPort(ip);
    };
    if s.starts_with('[') && s.ends_with(']') {
      if let Ok(ip) = Ipv6Addr::from_str(&s[1..s.len() - 1]) {
        return AuthDomain::Ip(ip.into());
      }
    } else if let Ok(ip) = Ipv4Addr::from_str(&s) {
      return AuthDomain::Ip(ip.into());
    }
    if let Some(s) = s.strip_prefix('.') {
      AuthDomain::Host(Cow::Owned(s.to_owned()))
    } else {
      AuthDomain::Host(Cow::Owned(s))
    }
  }
}

impl AuthDomain {
  /// (Ende only.) An entry's host: `*.{host}` for the host's subdomains,
  /// else as [`AuthDomain::from`]. A non-ASCII host is made ASCII, as a
  /// URL's is. `None` if it's badly formed: a `*` anywhere else, no host
  /// after `*.`, an IP after it (all its labels numeric), or a host that
  /// isn't a valid domain.
  pub fn parse(value: &str) -> Option<Self> {
    let (subdomains, value) = match value.strip_prefix("*.") {
      Some(rest) => (true, rest),
      None => (false, value),
    };
    if value.contains('*') {
      return None;
    }
    let value = to_ascii_host(value)?;
    if !subdomains {
      return Some(Self::from(value));
    }
    let host = value.split(':').next().unwrap_or_default();
    let numeric = host
      .split('.')
      .all(|label| label.bytes().all(|byte| byte.is_ascii_digit()));
    if numeric || value.contains('[') {
      return None;
    }
    Some(Self::Subdomains(Cow::Owned(value.to_lowercase())))
  }

  pub fn matches(&self, specifier: &Url) -> bool {
    let Some(host) = specifier.host_str() else {
      return false;
    };
    match *self {
      Self::Ip(ip) => {
        let AuthDomain::Ip(parsed) = AuthDomain::from(host) else {
          return false;
        };
        ip == parsed && specifier.port().is_none()
      }
      Self::IpPort(ip) => {
        let AuthDomain::Ip(parsed) = AuthDomain::from(host) else {
          return false;
        };
        // (Ende only.) The default port, which a URL leaves out, too.
        ip.ip() == parsed
          && specifier.port_or_known_default() == Some(ip.port())
      }
      Self::Host(ref expected) => {
        request_host(specifier, expected) == *expected
      }
      Self::Subdomains(ref parent) => is_subdomain(specifier, parent),
    }
  }

  /// (Ende only.) The host of a [`AuthDomain::Host`] that doesn't match
  /// `specifier` but that the upstream suffix rule would have sent its token
  /// to, because `specifier` is one of its subdomains.
  fn host_covering_subdomain(&self, specifier: &Url) -> Option<&str> {
    match self {
      Self::Host(host) if is_subdomain(specifier, host) => Some(host),
      _ => None,
    }
  }
}

/// (Ende only.) `value` (a host, maybe with a port) with a non-ASCII host
/// in the ASCII form a URL's host has. `None` if that isn't a valid domain.
fn to_ascii_host(value: &str) -> Option<Cow<'_, str>> {
  if value.is_ascii() {
    return Some(Cow::Borrowed(value));
  }
  let (host, port) = match value.split_once(':') {
    Some((host, port)) => (host, Some(port)),
    None => (value, None),
  };
  let url::Host::Domain(host) = url::Host::parse(host).ok()? else {
    return None;
  };
  Some(Cow::Owned(match port {
    Some(port) => format!("{host}:{port}"),
    None => host,
  }))
}

/// (Ende only.) `specifier`'s host, with its port if it has one.
fn host_and_port(specifier: &Url) -> Cow<'_, str> {
  let host = specifier.host_str().unwrap_or_default();
  match specifier.port() {
    Some(port) => Cow::Owned(format!("{host}:{port}")),
    None => Cow::Borrowed(host),
  }
}

/// (Ende only.) `specifier`'s host as `entry` names hosts: with the port if
/// `entry` names one (a default port included, which a URL leaves out),
/// else with the port if the URL has one.
fn request_host<'a>(specifier: &'a Url, entry: &str) -> Cow<'a, str> {
  if !entry.contains(':') {
    return host_and_port(specifier);
  }
  let host = specifier.host_str().unwrap_or_default();
  match specifier.port_or_known_default() {
    Some(port) => Cow::Owned(format!("{host}:{port}")),
    None => Cow::Borrowed(host),
  }
}

/// (Ende only.) Whether `specifier`'s host is a domain (not an IP) and,
/// with its port, ends in `.{parent}`.
fn is_subdomain(specifier: &Url, parent: &str) -> bool {
  matches!(specifier.host(), Some(url::Host::Domain(_)))
    && request_host(specifier, parent)
      .strip_suffix(parent)
      .is_some_and(|rest| rest.ends_with('.'))
}

/// (Ende only.) The names the user's tokens are read from, in the order
/// they rank: `ENDE_AUTH_TOKENS`, else `DENO_AUTH_TOKENS` (see `ende_env`).
pub const AUTH_TOKENS_NAMES: [&str; 2] =
  ["ENDE_AUTH_TOKENS", "DENO_AUTH_TOKENS"];

/// (Ende only.) Where Ende puts the entries an env file gives for either of
/// [`AUTH_TOKENS_NAMES`], in their syntax, instead of setting those names:
/// tokens from a project rank after the user's (the shell's, then the
/// tokens file's) and are still used. Children inherit it, so a child `ende`
/// ranks them last too. A program therefore doesn't see an env file's
/// `ENDE_AUTH_TOKENS` under that name. An env file can't set this name
/// itself (it refuses `ENDE_` names that aren't allowed).
pub const ENV_FILE_AUTH_TOKENS: &str = "ENDE_INTERNAL_ENV_FILE_AUTH_TOKENS";

/// (Ende only.) Where `name` ranks in [`AUTH_TOKENS_NAMES`], if it's one of
/// them. Matched as the platform matches environment variable names: in any
/// case on Windows.
pub fn auth_tokens_name_rank(name: &str) -> Option<usize> {
  AUTH_TOKENS_NAMES.iter().position(|candidate| {
    if cfg!(windows) {
      candidate.eq_ignore_ascii_case(name)
    } else {
      *candidate == name
    }
  })
}

/// (Ende only.) The value of [`ENV_FILE_AUTH_TOKENS`]: `inherited` (what
/// Ende started with, which comes first as any variable Ende started with
/// does), then `entries`, joined with `;`. `None` when there are none.
pub fn join_env_file_auth_tokens<'a>(
  inherited: Option<&'a str>,
  entries: impl IntoIterator<Item = &'a str>,
) -> Option<String> {
  let joined = inherited
    .into_iter()
    .chain(entries)
    .map(str::trim)
    .filter(|entry| !entry.is_empty())
    .collect::<Vec<_>>()
    .join(";");
  (!joined.is_empty()).then_some(joined)
}

impl AuthTokens {
  /// (Ende only.) Includes env files' tokens, after the variable's.
  pub fn new_from_sys<TSys: EnvVar>(sys: &TSys) -> Self {
    Self::new_with_file(
      ende_env::env_var(sys, "ENDE_AUTH_TOKENS").ok(),
      None,
      sys
        .env_var_os(ENV_FILE_AUTH_TOKENS)
        .and_then(|value| value.into_string().ok()),
    )
  }

  /// Create a new set of tokens based on the provided string. It is intended
  /// that the string be the value of an environment variable and the string is
  /// parsed for token values.  The string is expected to be a semi-colon
  /// separated string, where each value is `{token}@{hostname}`.
  pub fn new(maybe_tokens_str: Option<String>) -> Self {
    Self::new_with_file(maybe_tokens_str, None, None)
  }

  /// (Ende only.) The tokens of `ENDE_AUTH_TOKENS`, then those of the tokens
  /// file (`file` is its path and text), then env files' (`env_file_tokens`,
  /// the value of [`ENV_FILE_AUTH_TOKENS`]). The first entry for a host
  /// wins, so a project's tokens never override the user's. The file has one
  /// `{token}@{hostname}` entry per line, in the variable's syntax; blank
  /// lines and lines that start with `#` are skipped. No message includes a
  /// token.
  pub fn new_with_file(
    maybe_tokens_str: Option<String>,
    file: Option<(&std::path::Path, &str)>,
    env_file_tokens: Option<String>,
  ) -> Self {
    let mut tokens = Vec::new();
    push_variable_tokens(&mut tokens, maybe_tokens_str);
    if let Some((path, text)) = file {
      for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
          continue;
        }
        match parse_auth_token(line) {
          Some(token) => tokens.push(token),
          None => error!(
            "Badly formed auth token on line {} of {} discarded.",
            index + 1,
            path.display()
          ),
        }
      }
    }
    push_variable_tokens(&mut tokens, env_file_tokens);
    debug!("Parsed {} auth token(s).", tokens.len());

    Self(tokens)
  }

  /// Attempt to match the provided specifier to the tokens in the set,
  /// irrespective of scheme; the first match wins. (Ende only.) A host
  /// matches only itself, port included: `https://deno.land:8080/` matches a
  /// token with a host value of `deno.land:8080`, but not `deno.land`, and
  /// `https://www.deno.land/` doesn't match `deno.land`. A `*.deno.land`
  /// host matches any subdomain of `deno.land`, but not `deno.land` itself.
  /// The matching is case insensitive.
  pub fn get(&self, specifier: &Url) -> Option<&AuthToken> {
    // (Ende only.) A token isn't sent in the clear, except to this machine.
    let plain_http = specifier.scheme() == "http" && !is_loopback(specifier);
    let Some(token) = self.0.iter().find(|t| t.host.matches(specifier)) else {
      // (Ende only.) Upstream sent a host's token to its subdomains too.
      if !plain_http
        && let Some(host) = self
          .0
          .iter()
          .find_map(|t| t.host.host_covering_subdomain(specifier))
      {
        warn_not_sent_to_subdomain_once(host, &host_and_port(specifier));
      }
      return None;
    };
    if plain_http {
      warn_plain_http_once(specifier);
      return None;
    }
    Some(token)
  }
}

/// (Ende only.) Parses a variable's `;`-separated entries onto `tokens`.
fn push_variable_tokens(
  tokens: &mut Vec<AuthToken>,
  tokens_str: Option<String>,
) {
  let Some(tokens_str) = tokens_str else {
    return;
  };
  for token_str in tokens_str.trim().split(';') {
    match parse_auth_token(token_str) {
      Some(token) => tokens.push(token),
      None => error!("Badly formed auth token discarded."),
    }
  }
}

/// (Ende only.) Whether `url`'s host is this machine: `localhost`, a name
/// under it, or a loopback IP (an IPv4-mapped one too). The same rule as
/// `is_loopback_host` in ext/fetch/proxy.rs, which this crate can't share
/// (it's built for wasm32 through ende_resolver).
fn is_loopback(url: &Url) -> bool {
  match url.host() {
    Some(url::Host::Domain(domain)) => {
      domain.eq_ignore_ascii_case("localhost") || is_localhost_subdomain(domain)
    }
    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
    Some(url::Host::Ipv6(ip)) => {
      ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback())
    }
    None => false,
  }
}

/// (Ende only.) Whether `host` is a subdomain of `localhost`, which Ende
/// resolves to this machine. The same test as
/// `ende_permissions::is_localhost_subdomain`, which this crate can't use.
fn is_localhost_subdomain(host: &str) -> bool {
  let name = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
  name.len() > ".localhost".len() && name.ends_with(".localhost")
}

/// (Ende only.) Once per host and process.
fn warn_plain_http_once(url: &Url) {
  static WARNED: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());
  let host = url.host_str().unwrap_or_default().to_string();
  let mut warned = WARNED.lock().unwrap();
  if !warned.contains(&host) {
    log::warn!(
      "{} An auth token is set for {host}, but it isn't sent over plain http; use https.",
      deno_terminal::colors::yellow("Warning")
    );
    warned.push(host);
  }
}

/// (Ende only.) Once per token host and request host, and process. Returns
/// whether it warned.
fn warn_not_sent_to_subdomain_once(
  token_host: &str,
  request_host: &str,
) -> bool {
  static WARNED: std::sync::Mutex<Vec<(String, String)>> =
    std::sync::Mutex::new(Vec::new());
  let pair = (token_host.to_string(), request_host.to_string());
  let mut warned = WARNED.lock().unwrap();
  if warned.contains(&pair) {
    return false;
  }
  log::warn!(
    "{} {}",
    deno_terminal::colors::yellow("Warning"),
    not_sent_to_subdomain_message(token_host, request_host)
  );
  warned.push(pair);
  true
}

/// (Ende only.)
fn not_sent_to_subdomain_message(
  token_host: &str,
  request_host: &str,
) -> String {
  format!(
    "An auth token is set for {token_host}, but it isn't sent to {request_host}: a token goes only to the host it names. To send it to subdomains too, add an entry for *.{token_host}."
  )
}

/// One `{token}@{hostname}` or `{username}:{password}@{hostname}` entry.
fn parse_auth_token(token_str: &str) -> Option<AuthToken> {
  if !token_str.contains('@') {
    return None;
  }
  let mut iter = token_str.rsplitn(2, '@');
  // (Ende only.) A badly formed `*.` entry is discarded.
  let host = AuthDomain::parse(iter.next().unwrap())?;
  let token = iter.next().unwrap();
  if token.contains(':') {
    let mut iter = token.rsplitn(2, ':');
    let password = iter.next().unwrap().to_owned();
    let username = iter.next().unwrap().to_owned();
    Some(AuthToken {
      host,
      token: AuthTokenData::Basic { username, password },
    })
  } else {
    Some(AuthToken {
      host,
      token: AuthTokenData::Bearer(token.to_string()),
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_auth_token() {
    let auth_tokens = AuthTokens::new(Some("abc123@deno.land".to_string()));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123"
    );
    // (Ende only.) A token goes only to the host it names.
    let fixture = Url::parse("https://www.deno.land/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("http://127.0.0.1:8080/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("https://deno.land.example.com/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("https://deno.land:8080/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
  }

  // (Ende only.) Not in the clear, except to this machine.
  #[test]
  fn test_auth_tokens_not_over_plain_http() {
    let auth_tokens = AuthTokens::new(Some(
      "abc@example.com;def@localhost:4545;ghi@127.0.0.1".to_string(),
    ));
    let get = |url: &str| auth_tokens.get(&Url::parse(url).unwrap()).is_some();
    assert!(get("https://example.com/mod.ts"));
    assert!(!get("http://example.com/mod.ts"));
    assert!(get("http://localhost:4545/mod.ts"));
    assert!(get("http://127.0.0.1/mod.ts"));
  }

  // (Ende only.)
  #[test]
  fn test_auth_tokens_file() {
    let path = std::path::Path::new("auth_tokens");
    let file =
      "# a comment\n\n  abc123@deno.land  \nuser:pass@example.com\nbad\n";
    let auth_tokens = AuthTokens::new_with_file(None, Some((path, file)), None);
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123"
    );
    let fixture = Url::parse("https://example.com/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      format!("Basic {}", BASE64_STANDARD.encode("user:pass"))
    );
    // the variable's entries win over the file's for a host
    let auth_tokens = AuthTokens::new_with_file(
      Some("fromenv@deno.land".to_string()),
      Some((path, file)),
      None,
    );
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer fromenv"
    );
    // and both are used
    let fixture = Url::parse("https://example.com/x/mod.ts").unwrap();
    assert!(auth_tokens.get(&fixture).is_some());
    // Env files' tokens come after the variable's and the file's, and are
    // used for other hosts
    let auth_tokens = AuthTokens::new_with_file(
      Some("fromvar@example.com".to_string()),
      Some((path, file)),
      Some("project@deno.land;project@example.com;other@other.com".to_string()),
    );
    let get = |url: &str| {
      auth_tokens
        .get(&Url::parse(url).unwrap())
        .map(|token| token.to_string())
    };
    assert_eq!(get("https://deno.land/x/mod.ts").unwrap(), "Bearer abc123");
    assert_eq!(
      get("https://example.com/x/mod.ts").unwrap(),
      "Bearer fromvar"
    );
    assert_eq!(get("https://other.com/x/mod.ts").unwrap(), "Bearer other");
  }

  // (Ende only.)
  #[test]
  fn test_auth_tokens_name_rank() {
    assert_eq!(auth_tokens_name_rank("ENDE_AUTH_TOKENS"), Some(0));
    assert_eq!(auth_tokens_name_rank("DENO_AUTH_TOKENS"), Some(1));
    assert_eq!(auth_tokens_name_rank("ENDE_AUTH_TOKEN"), None);
    assert_eq!(auth_tokens_name_rank(ENV_FILE_AUTH_TOKENS), None);
    let lower = auth_tokens_name_rank("ende_auth_tokens");
    assert_eq!(lower, if cfg!(windows) { Some(0) } else { None });
  }

  // (Ende only.)
  #[test]
  fn test_join_env_file_auth_tokens() {
    assert_eq!(join_env_file_auth_tokens(None, []), None);
    assert_eq!(join_env_file_auth_tokens(Some(""), [" "]), None);
    assert_eq!(
      join_env_file_auth_tokens(Some("a@x"), ["b@y", " c@z "]).as_deref(),
      Some("a@x;b@y;c@z")
    );
    assert_eq!(
      join_env_file_auth_tokens(None, ["b@y"]).as_deref(),
      Some("b@y")
    );
  }

  #[test]
  fn test_auth_tokens_multiple() {
    let auth_tokens =
      AuthTokens::new(Some("abc123@deno.land;def456@example.com".to_string()));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123".to_string()
    );
    let fixture = Url::parse("https://example.com/a/file.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer def456".to_string()
    );
  }

  #[test]
  fn test_auth_tokens_space() {
    let auth_tokens = AuthTokens::new(Some(
      " abc123@deno.land;def456@example.com\t".to_string(),
    ));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123".to_string()
    );
    let fixture = Url::parse("https://example.com/a/file.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer def456".to_string()
    );
  }

  #[test]
  fn test_auth_tokens_newline() {
    let auth_tokens = AuthTokens::new(Some(
      "\nabc123@deno.land;def456@example.com\n".to_string(),
    ));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123".to_string()
    );
    let fixture = Url::parse("https://example.com/a/file.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer def456".to_string()
    );
  }

  #[test]
  fn test_auth_tokens_port() {
    let auth_tokens =
      AuthTokens::new(Some("abc123@deno.land:8080".to_string()));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("https://deno.land:8080/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123".to_string()
    );
  }

  #[test]
  fn test_auth_tokens_contain_at() {
    let auth_tokens = AuthTokens::new(Some("abc@123@deno.land".to_string()));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc@123".to_string()
    );
  }

  #[test]
  fn test_auth_token_basic() {
    let auth_tokens = AuthTokens::new(Some("abc:123@deno.land".to_string()));
    let fixture = Url::parse("https://deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Basic YWJjOjEyMw=="
    );
    // (Ende only.) A token goes only to the host it names.
    let fixture = Url::parse("https://www.deno.land/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("http://127.0.0.1:8080/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("https://deno.land.example.com/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
    let fixture = Url::parse("https://deno.land:8080/x/mod.ts").unwrap();
    assert_eq!(auth_tokens.get(&fixture), None);
  }

  #[test]
  fn test_parse_ip() {
    let ip = AuthDomain::from("[2001:db8:a::123]");
    assert_eq!("Ip(2001:db8:a::123)", format!("{ip:?}"));
    let ip = AuthDomain::from("[2001:db8:a::123]:8080");
    assert_eq!("IpPort([2001:db8:a::123]:8080)", format!("{ip:?}"));
    let ip = AuthDomain::from("1.1.1.1");
    assert_eq!("Ip(1.1.1.1)", format!("{ip:?}"));
  }

  #[test]
  fn test_case_insensitive() {
    let domain = AuthDomain::from("EXAMPLE.com");
    assert!(domain.matches(&Url::parse("http://example.com").unwrap()));
    assert!(domain.matches(&Url::parse("http://example.COM").unwrap()));
  }

  #[test]
  fn test_matches() {
    let candidates = [
      "example.com",
      "www.example.com",
      "1.1.1.1",
      "[2001:db8:a::123]",
      // These will never match
      "example.com.evil.com",
      "1.1.1.1.evil.com",
      "notexample.com",
      "www.notexample.com",
    ];
    // (Ende only.) A host matches only itself; `*.` matches its subdomains
    // (not itself); a leading `.` is dropped.
    let domains = [
      ("example.com", vec!["example.com"]),
      (".example.com", vec!["example.com"]),
      ("*.example.com", vec!["www.example.com"]),
      ("www.example.com", vec!["www.example.com"]),
      ("1.1.1.1", vec!["1.1.1.1"]),
      ("[2001:db8:a::123]", vec!["[2001:db8:a::123]"]),
    ];
    let url = |c: &str| Url::parse(&format!("http://{c}")).unwrap();
    let url_port = |c: &str| Url::parse(&format!("http://{c}:8080")).unwrap();

    // Generate each candidate with and without a port
    let candidates = candidates
      .into_iter()
      .flat_map(|c| [url(c), url_port(c)])
      .collect::<Vec<_>>();

    for (domain, expected_domain) in domains {
      // Test without a port -- all candidates return without a port
      let auth_domain = AuthDomain::parse(domain).unwrap();
      let actual = candidates
        .iter()
        .filter(|c| auth_domain.matches(c))
        .cloned()
        .collect::<Vec<_>>();
      let expected = expected_domain.iter().map(|u| url(u)).collect::<Vec<_>>();
      assert_eq!(actual, expected);

      // Test with a port, all candidates return with a port
      let auth_domain = AuthDomain::parse(&format!("{domain}:8080")).unwrap();
      let actual = candidates
        .iter()
        .filter(|c| auth_domain.matches(c))
        .cloned()
        .collect::<Vec<_>>();
      let expected = expected_domain
        .iter()
        .map(|u| url_port(u))
        .collect::<Vec<_>>();
      assert_eq!(actual, expected);
    }
  }

  // (Ende only.)
  #[test]
  fn test_auth_tokens_subdomains() {
    let auth_tokens = AuthTokens::new(Some(
      "sub@*.example.com;port@*.example.org:8080".to_string(),
    ));
    let get = |url: &str| {
      auth_tokens
        .get(&Url::parse(url).unwrap())
        .map(|token| token.to_string())
    };
    assert_eq!(get("https://www.example.com/").unwrap(), "Bearer sub");
    assert_eq!(get("https://a.b.c.example.com/").unwrap(), "Bearer sub");
    assert_eq!(get("https://WWW.Example.COM/").unwrap(), "Bearer sub");
    // not the apex
    assert_eq!(get("https://example.com/"), None);
    // on a dot boundary
    assert_eq!(get("https://notexample.com/"), None);
    assert_eq!(get("https://www.example.com.evil.com/"), None);
    // ports as for a host
    assert_eq!(get("https://www.example.com:8080/"), None);
    assert_eq!(get("https://www.example.org:8080/").unwrap(), "Bearer port");
    assert_eq!(get("https://a.b.example.org:8080/").unwrap(), "Bearer port");
    assert_eq!(get("https://www.example.org/"), None);
    assert_eq!(get("https://example.org:8080/"), None);
  }

  // (Ende only.) The apex needs its own entry; the first match wins.
  #[test]
  fn test_auth_tokens_subdomains_and_apex() {
    let auth_tokens = AuthTokens::new(Some(
      "special@api.example.com;sub@*.example.com;apex@example.com".to_string(),
    ));
    let get = |url: &str| {
      auth_tokens
        .get(&Url::parse(url).unwrap())
        .unwrap()
        .to_string()
    };
    assert_eq!(get("https://api.example.com/"), "Bearer special");
    assert_eq!(get("https://www.example.com/"), "Bearer sub");
    assert_eq!(get("https://example.com/"), "Bearer apex");
  }

  // (Ende only.)
  #[test]
  fn test_auth_tokens_leading_dot_is_exact() {
    let auth_tokens = AuthTokens::new(Some("abc@.example.com".to_string()));
    let get = |url: &str| auth_tokens.get(&Url::parse(url).unwrap()).is_some();
    assert!(get("https://example.com/"));
    assert!(!get("https://www.example.com/"));
    assert_eq!(
      AuthDomain::parse(".example.com"),
      Some(AuthDomain::Host("example.com".into()))
    );
  }

  // (Ende only.)
  #[test]
  fn test_malformed_wildcards_discarded() {
    for host in [
      "*",
      "*.",
      "*.:8080",
      "*example.com",
      "**.example.com",
      "*.*.example.com",
      "www.*.example.com",
      "example.*",
      ".*.example.com",
      "*.1.1.1.1",
      "*.1.1.1.1:8080",
      "*.[2001:db8:a::123]",
      "*.[2001:db8:a::123]:8080",
      // all-numeric labels read as an IP
      "*.0.0.1",
      "*.0.0.1:4545",
      "*.1",
      "*.1:4545",
      // not a valid domain
      "bü cher.de",
      "*.bü cher.de",
    ] {
      assert_eq!(AuthDomain::parse(host), None, "{host}");
      let auth_tokens = AuthTokens::new(Some(format!("abc@{host}")));
      assert!(auth_tokens.0.is_empty(), "{host}");
    }
    // the other entries are kept
    let auth_tokens =
      AuthTokens::new(Some("bad@*.*.example.com;good@example.com".to_string()));
    assert_eq!(auth_tokens.0.len(), 1);
    assert_eq!(
      AuthDomain::parse("*.example.com:8080"),
      Some(AuthDomain::Subdomains("example.com:8080".into()))
    );
  }

  // (Ende only.) A host's token that the old suffix rule would have sent to
  // a subdomain warns, once per token host and request host.
  #[test]
  fn test_not_sent_to_subdomain_warning() {
    let auth_tokens = AuthTokens::new(Some(
      "abc@warn-once.test;def@port.warn-once.test:8080".to_string(),
    ));
    let get = |url: &str| auth_tokens.get(&Url::parse(url).unwrap()).is_some();
    assert!(!get("https://a.warn-once.test/"));
    // get warned, so the pair is taken
    assert!(!warn_not_sent_to_subdomain_once(
      "warn-once.test",
      "a.warn-once.test"
    ));
    // and it doesn't warn again
    assert!(!get("https://a.warn-once.test/"));
    // another request host is another pair
    assert!(!get("https://b.c.warn-once.test/"));
    assert!(!warn_not_sent_to_subdomain_once(
      "warn-once.test",
      "b.c.warn-once.test"
    ));
    // with a port
    assert!(!get("https://x.port.warn-once.test:8080/"));
    assert!(!warn_not_sent_to_subdomain_once(
      "port.warn-once.test:8080",
      "x.port.warn-once.test:8080"
    ));
    // a host it doesn't cover anyway doesn't warn
    assert!(!get("https://notwarn-once.test/"));
    assert!(warn_not_sent_to_subdomain_once(
      "warn-once.test",
      "notwarn-once.test"
    ));
    assert_eq!(
      not_sent_to_subdomain_message("example.com", "sub.example.com"),
      "An auth token is set for example.com, but it isn't sent to \
       sub.example.com: a token goes only to the host it names. To send it \
       to subdomains too, add an entry for *.example.com."
    );
  }

  // (Ende only.) Tokens aren't sent over plain http anyway.
  #[test]
  fn test_no_subdomain_warning_over_plain_http() {
    let auth_tokens = AuthTokens::new(Some("abc@plain-http.test".to_string()));
    let url = Url::parse("http://a.plain-http.test/").unwrap();
    assert_eq!(auth_tokens.get(&url), None);
    assert!(warn_not_sent_to_subdomain_once(
      "plain-http.test",
      "a.plain-http.test"
    ));
  }

  // (Ende only.) A `*.` entry never matches an IP, however it was made.
  #[test]
  fn test_subdomains_never_match_ips() {
    for (parent, url) in [
      ("0.0.1:4545", "http://127.0.0.1:4545/"),
      ("1:4545", "http://127.0.0.1:4545/"),
      ("0.1", "https://10.0.0.1/"),
    ] {
      let domain = AuthDomain::Subdomains(parent.to_string().into());
      assert!(!domain.matches(&Url::parse(url).unwrap()), "{parent}");
    }
  }

  // (Ende only.) An entry's port matches a URL's default port, which a URL
  // leaves out.
  #[test]
  fn test_auth_tokens_default_ports() {
    let auth_tokens = AuthTokens::new(Some(
      "a@example.com:443;b@*.example.com:443;c@localhost:80;d@*.localhost:80;e@example.net:8080;f@1.1.1.1:443"
        .to_string(),
    ));
    let get = |url: &str| {
      auth_tokens
        .get(&Url::parse(url).unwrap())
        .map(|token| token.to_string())
    };
    assert_eq!(get("https://example.com/").unwrap(), "Bearer a");
    assert_eq!(get("https://example.com:443/").unwrap(), "Bearer a");
    assert_eq!(get("https://www.example.com/").unwrap(), "Bearer b");
    assert_eq!(get("http://localhost/").unwrap(), "Bearer c");
    assert_eq!(get("http://app.localhost:80/").unwrap(), "Bearer d");
    assert_eq!(get("https://1.1.1.1/").unwrap(), "Bearer f");
    // a non-default port is still exact
    assert_eq!(get("https://example.net/"), None);
    assert_eq!(get("https://example.net:8080/").unwrap(), "Bearer e");
    assert_eq!(get("https://example.com:8443/"), None);
    assert_eq!(get("https://localhost/"), None);
    // http's default port
    let domain = AuthDomain::parse("example.org:80").unwrap();
    assert!(domain.matches(&Url::parse("http://example.org/").unwrap()));
    assert!(!domain.matches(&Url::parse("https://example.org/").unwrap()));
    // an entry without a port still needs a URL without one
    let domain = AuthDomain::parse("example.org").unwrap();
    assert!(domain.matches(&Url::parse("https://example.org:443/").unwrap()));
    assert!(!domain.matches(&Url::parse("https://example.org:8443/").unwrap()));
  }

  // (Ende only.) A URL's host is ASCII, so an entry's is made ASCII too.
  #[test]
  fn test_auth_tokens_non_ascii_hosts() {
    let auth_tokens = AuthTokens::new(Some(
      "exact@bücher.de;sub@*.BÜCHER.example;port@bücher.ch:8080".to_string(),
    ));
    let get = |url: &str| {
      auth_tokens
        .get(&Url::parse(url).unwrap())
        .map(|token| token.to_string())
    };
    assert_eq!(get("https://bücher.de/").unwrap(), "Bearer exact");
    assert_eq!(get("https://xn--bcher-kva.de/").unwrap(), "Bearer exact");
    assert_eq!(get("https://www.bücher.example/").unwrap(), "Bearer sub");
    assert_eq!(get("https://bücher.example/"), None);
    assert_eq!(get("https://bücher.ch:8080/").unwrap(), "Bearer port");
    assert_eq!(
      AuthDomain::parse("*.bücher.de"),
      Some(AuthDomain::Subdomains("xn--bcher-kva.de".into()))
    );
  }

  // (Ende only.) Ende resolves `*.localhost` names to this machine.
  #[test]
  fn test_localhost_subdomains_are_loopback() {
    let loopback = |url: &str| is_loopback(&Url::parse(url).unwrap());
    assert!(loopback("http://localhost/"));
    assert!(loopback("http://app.localhost/"));
    assert!(loopback("http://A.B.LocalHost./"));
    assert!(loopback("http://127.1.2.3/"));
    assert!(loopback("http://[::1]/"));
    assert!(loopback("http://[::ffff:127.0.0.1]/"));
    assert!(!loopback("http://[::ffff:10.0.0.1]/"));
    assert!(!loopback("http://[::2]/"));
    assert!(!loopback("http://128.0.0.1/"));
    assert!(!loopback("http://localhost.com/"));
    assert!(!loopback("http://notlocalhost/"));
    let auth_tokens = AuthTokens::new(Some(
      "abc@app.localhost:4545;def@*.localhost".to_string(),
    ));
    let get = |url: &str| auth_tokens.get(&Url::parse(url).unwrap()).is_some();
    assert!(get("http://app.localhost:4545/"));
    assert!(get("http://a.b.localhost/"));
    assert!(!get("http://localhost.com/"));
  }
}
