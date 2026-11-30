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

/// An authorization domain, either an exact or suffix match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthDomain {
  Ip(IpAddr),
  IpPort(SocketAddr),
  /// Suffix match, no dot. May include a port.
  Suffix(Cow<'static, str>),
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
      AuthDomain::Suffix(Cow::Owned(s.to_owned()))
    } else {
      AuthDomain::Suffix(Cow::Owned(s))
    }
  }
}

impl AuthDomain {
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
        ip.ip() == parsed && specifier.port() == Some(ip.port())
      }
      Self::Suffix(ref suffix) => {
        let hostname = if let Some(port) = specifier.port() {
          Cow::Owned(format!("{}:{}", host, port))
        } else {
          Cow::Borrowed(host)
        };

        if suffix.len() == hostname.len() {
          return suffix == &hostname;
        }

        // If it's a suffix match, ensure a dot
        if hostname.ends_with(suffix.as_ref())
          && hostname.ends_with(&format!(".{suffix}"))
        {
          return true;
        }

        false
      }
    }
  }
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

  /// Attempt to match the provided specifier to the tokens in the set.  The
  /// matching occurs from the right of the hostname plus port, irrespective of
  /// scheme.  For example `https://www.deno.land:8080/` would match a token
  /// with a host value of `deno.land:8080` but not match `www.deno.land`.  The
  /// matching is case insensitive.
  pub fn get(&self, specifier: &Url) -> Option<&AuthToken> {
    let token = self.0.iter().find(|t| t.host.matches(specifier))?;
    // (Ende only.) A token isn't sent in the clear, except to this machine.
    if specifier.scheme() == "http" && !is_loopback(specifier) {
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

/// (Ende only.)
fn is_loopback(url: &Url) -> bool {
  match url.host() {
    Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
    Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
    Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
    None => false,
  }
}

/// (Ende only.) Once per host and process.
fn warn_plain_http_once(url: &Url) {
  static WARNED: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());
  let host = url.host_str().unwrap_or_default().to_string();
  let mut warned = WARNED.lock().unwrap();
  if !warned.contains(&host) {
    log::warn!(
      "Warning An auth token is set for {host}, but it isn't sent over plain http; use https."
    );
    warned.push(host);
  }
}

/// One `{token}@{hostname}` or `{username}:{password}@{hostname}` entry.
fn parse_auth_token(token_str: &str) -> Option<AuthToken> {
  if !token_str.contains('@') {
    return None;
  }
  let mut iter = token_str.rsplitn(2, '@');
  let host = AuthDomain::from(iter.next().unwrap());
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
    let fixture = Url::parse("https://www.deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Bearer abc123".to_string()
    );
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
    let fixture = Url::parse("https://www.deno.land/x/mod.ts").unwrap();
    assert_eq!(
      auth_tokens.get(&fixture).unwrap().to_string(),
      "Basic YWJjOjEyMw==".to_string()
    );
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
    let domains = [
      ("example.com", vec!["example.com", "www.example.com"]),
      (".example.com", vec!["example.com", "www.example.com"]),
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
      let auth_domain = AuthDomain::from(domain);
      let actual = candidates
        .iter()
        .filter(|c| auth_domain.matches(c))
        .cloned()
        .collect::<Vec<_>>();
      let expected = expected_domain.iter().map(|u| url(u)).collect::<Vec<_>>();
      assert_eq!(actual, expected);

      // Test with a port, all candidates return with a port
      let auth_domain = AuthDomain::from(&format!("{domain}:8080"));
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
}
