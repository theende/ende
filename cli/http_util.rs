// Copyright 2018-2026 the Deno authors. MIT license.

use std::pin::Pin;
use std::sync::Arc;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;

use boxed_error::Boxed;
use bytes::Bytes;
use deno_error::JsError;
use deno_error::JsErrorBox;
use ende_cache_dir::file_fetcher::RedirectHeaderParseError;
use ende_core::error::AnyError;
use ende_core::futures::StreamExt;
use ende_core::serde;
use ende_core::serde_json;
use ende_core::url::Url;
use ende_lib::version::ENDE_VERSION_INFO;
use ende_runtime::ende_fetch;
use ende_runtime::ende_fetch::CreateHttpClientOptions;
use ende_runtime::ende_fetch::ResBody;
use ende_runtime::ende_fetch::create_http_client;
use ende_runtime::ende_fetch::dns::ResolvedDenyCheckKind;
use ende_runtime::ende_permissions::PermissionsContainer;
use ende_runtime::ende_tls::RootCertStoreProvider;
use http::HeaderMap;
use http::StatusCode;
use http::header::CONTENT_ENCODING;
use http::header::CONTENT_LENGTH;
use http::header::HeaderName;
use http::header::HeaderValue;
use http_body_util::BodyExt;
use once_cell::sync::OnceCell;
use thiserror::Error;

use crate::util::progress_bar::UpdateGuard;

#[derive(Debug, Error)]
pub enum SendError {
  #[error(transparent)]
  Send(#[from] ende_fetch::ClientSendError),
  #[error(transparent)]
  InvalidUri(#[from] http::uri::InvalidUri),
  /// (Ende only.)
  #[error(transparent)]
  Timeout(#[from] HttpTimeoutError),
}

/// (Ende only.) How long a request for a module or a package may wait on the
/// server. Neither limit caps a whole download: a large file that keeps
/// arriving is never cut off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HttpTimeouts {
  /// Opening the connection.
  pub connect: Option<Duration>,
  /// Hearing nothing from the server: from sending the request until the
  /// response starts, and between any two pieces of the body.
  pub read_idle: Option<Duration>,
}

impl HttpTimeouts {
  pub const DEFAULT: Self = Self {
    connect: Some(Duration::from_secs(30)),
    read_idle: Some(Duration::from_secs(60)),
  };

  /// The longest limit; anything longer is this.
  const MAX_SECONDS: u64 = 365 * 24 * 60 * 60;

  /// From `--http-timeout` or `ENDE_HTTP_TIMEOUT`: `None` (neither given)
  /// is the default, 0 is no limit, and any other number of seconds (at
  /// most a year) is the limit for both.
  pub fn from_seconds(seconds: Option<u64>) -> Self {
    match seconds {
      None => Self::DEFAULT,
      Some(0) => Self::default(),
      Some(seconds) => {
        let limit = Duration::from_secs(seconds.min(Self::MAX_SECONDS));
        Self {
          connect: Some(limit),
          read_idle: Some(limit),
        }
      }
    }
  }
}

pub use ende_resolver::display::redacted_url;
pub use ende_resolver::display::redacted_url_text;

/// (Ende only.) A server took longer than the [`HttpTimeouts`] allow.
#[derive(Debug, Error, JsError)]
#[class("TimedOut")]
#[error(
  "{} {}s {} {}. Wait longer with --http-timeout=<seconds> or ENDE_HTTP_TIMEOUT (0 waits forever).",
  .stage.as_str(),
  .limit.as_secs(),
  .stage.preposition(),
  .url
)]
pub struct HttpTimeoutError {
  stage: HttpTimeoutStage,
  limit: Duration,
  url: String,
}

#[derive(Debug, Clone, Copy)]
enum HttpTimeoutStage {
  Connect,
  Response,
  Body,
}

impl HttpTimeoutStage {
  fn as_str(&self) -> &'static str {
    match self {
      Self::Connect => "Could not connect within",
      Self::Response => "No response within",
      Self::Body => "No data within",
    }
  }

  fn preposition(&self) -> &'static str {
    match self {
      Self::Connect => "to",
      Self::Response => "from",
      Self::Body => "while downloading",
    }
  }
}

/// (Ende only.) Sends `request`, failing with an [`HttpTimeoutError`] when
/// the server is silent for longer than `timeouts` allow. The response body
/// carries the idle limit with it.
///
/// The wait for the response is only limited for requests without a body:
/// for an upload (`ende publish`), that wait includes sending the body,
/// which may take long on a slow connection.
async fn send_with_timeouts(
  client: ende_fetch::Client,
  request: http::Request<ende_fetch::ReqBody>,
  timeouts: HttpTimeouts,
) -> Result<http::Response<ResBody>, SendError> {
  let url = redacted_url_text(&request.uri().to_string());
  let response_limit = timeouts
    .read_idle
    .filter(|_| matches!(request.body(), ende_fetch::ReqBody::Empty(_)));
  let send = client.send(request);
  let result =
    match response_limit {
      Some(limit) => tokio::time::timeout(limit, send).await.map_err(|_| {
        HttpTimeoutError {
          stage: HttpTimeoutStage::Response,
          limit,
          url: url.clone(),
        }
      })?,
      None => send.await,
    };
  let response = result.map_err(|err| match timeouts.connect {
    Some(limit) if err.is_connect_error() && is_timed_out(&err) => {
      SendError::Timeout(HttpTimeoutError {
        stage: HttpTimeoutStage::Connect,
        limit,
        url: url.clone(),
      })
    }
    _ => SendError::Send(err),
  })?;
  // A limit too far off to compute is no limit.
  let body_limit = timeouts
    .read_idle
    .filter(|limit| tokio::time::Instant::now().checked_add(*limit).is_some());
  Ok(match body_limit {
    Some(limit) => response.map(|body| {
      http_body_util::BodyExt::boxed(IdleTimeoutBody {
        inner: body,
        limit,
        sleep: Box::pin(tokio::time::sleep(limit)),
        url,
      })
    }),
    None => response,
  })
}

/// Whether an `io::Error` with `TimedOut` caused `err` (the connector's
/// connect timeout reports itself that way).
fn is_timed_out(err: &(dyn std::error::Error + 'static)) -> bool {
  let mut source = Some(err);
  while let Some(err) = source {
    if let Some(io_err) = err.downcast_ref::<std::io::Error>()
      && io_err.kind() == std::io::ErrorKind::TimedOut
    {
      return true;
    }
    source = err.source();
  }
  false
}

/// (Ende only.) A response body that fails when no data arrives for
/// `limit`.
struct IdleTimeoutBody {
  inner: ResBody,
  limit: Duration,
  sleep: Pin<Box<tokio::time::Sleep>>,
  url: String,
}

impl http_body::Body for IdleTimeoutBody {
  type Data = Bytes;
  type Error = JsErrorBox;

  fn poll_frame(
    mut self: Pin<&mut Self>,
    cx: &mut Context<'_>,
  ) -> Poll<Option<Result<http_body::Frame<Bytes>, JsErrorBox>>> {
    let this = &mut *self;
    match Pin::new(&mut this.inner).poll_frame(cx) {
      Poll::Ready(frame) => {
        if let Some(deadline) =
          tokio::time::Instant::now().checked_add(this.limit)
        {
          this.sleep.as_mut().reset(deadline);
        }
        Poll::Ready(frame)
      }
      Poll::Pending => match this.sleep.as_mut().poll(cx) {
        Poll::Ready(()) => {
          Poll::Ready(Some(Err(JsErrorBox::from_err(HttpTimeoutError {
            stage: HttpTimeoutStage::Body,
            limit: this.limit,
            url: this.url.clone(),
          }))))
        }
        Poll::Pending => Poll::Pending,
      },
    }
  }

  fn is_end_stream(&self) -> bool {
    self.inner.is_end_stream()
  }

  fn size_hint(&self) -> http_body::SizeHint {
    self.inner.size_hint()
  }
}

pub struct HttpClientProvider {
  options: CreateHttpClientOptions,
  root_cert_store_provider: Option<Arc<dyn RootCertStoreProvider>>,
  client: OnceCell<ende_fetch::Client>,
  timeouts: HttpTimeouts,
}

impl std::fmt::Debug for HttpClientProvider {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("HttpClient")
      .field("options", &self.options)
      .finish()
  }
}

impl HttpClientProvider {
  pub fn new(
    root_cert_store_provider: Option<Arc<dyn RootCertStoreProvider>>,
    unsafely_ignore_certificate_errors: Option<Vec<String>>,
  ) -> Self {
    Self {
      options: CreateHttpClientOptions {
        unsafely_ignore_certificate_errors,
        ..Default::default()
      },
      root_cert_store_provider,
      client: OnceCell::new(),
      timeouts: HttpTimeouts::default(),
    }
  }

  /// (Ende only.) Limits how long requests wait on a server (none by
  /// default).
  pub fn with_timeouts(mut self, timeouts: HttpTimeouts) -> Self {
    self.options.connect_timeout = timeouts.connect;
    self.timeouts = timeouts;
    self
  }

  /// Makes every connection this provider's clients open re-check the address
  /// it resolved to against the `--deny-import` list.
  ///
  /// The import permission check runs on the specifier's hostname before any
  /// DNS lookup, so on its own it cannot see that a name resolves to a denied
  /// address. Used by the module fetcher, whose requests are the ones
  /// `--deny-import` governs.
  pub fn with_import_permissions(
    mut self,
    permissions: PermissionsContainer,
  ) -> Self {
    self.options.permissions = Some(permissions);
    self.options.resolved_deny_check_kind = ResolvedDenyCheckKind::Import;
    self
  }

  pub fn get_or_create(&self) -> Result<HttpClient, JsErrorBox> {
    let client = self.client.get_or_try_init(|| {
      create_http_client(
        ENDE_VERSION_INFO.user_agent,
        CreateHttpClientOptions {
          root_cert_store: match &self.root_cert_store_provider {
            Some(provider) => Some(provider.get_or_try_init()?.clone()),
            None => None,
          },
          ..self.options.clone()
        },
      )
      .map_err(JsErrorBox::from_err)
    })?;
    Ok(HttpClient {
      client: client.clone(),
      timeouts: self.timeouts,
    })
  }
}

#[derive(Debug, Error, JsError)]
#[class(type)]
#[error("Bad response: {:?}{}", .status_code, .response_text.as_ref().map(|s| format!("\n\n{}", s)).unwrap_or_else(String::new))]
pub struct BadResponseError {
  pub status_code: StatusCode,
  pub response_text: Option<String>,
}

#[derive(Debug, Boxed, JsError)]
pub struct DownloadError(pub Box<DownloadErrorKind>);

#[derive(Debug, Error, JsError)]
pub enum DownloadErrorKind {
  #[class(inherit)]
  #[error(transparent)]
  Fetch(ende_fetch::ClientSendError),
  #[class(inherit)]
  #[error(transparent)]
  UrlParse(#[from] ende_core::url::ParseError),
  #[class(generic)]
  #[error(transparent)]
  HttpParse(#[from] http::Error),
  #[class(inherit)]
  #[error(transparent)]
  Json(#[from] serde_json::Error),
  #[class(generic)]
  #[error(transparent)]
  ToStr(#[from] http::header::ToStrError),
  #[class(inherit)]
  #[error(transparent)]
  RedirectHeaderParse(RedirectHeaderParseError),
  #[class(type)]
  #[error("Too many redirects.")]
  TooManyRedirects,
  #[class(inherit)]
  #[error(transparent)]
  BadResponse(#[from] BadResponseError),
  #[class("Http")]
  #[error("Not Found.")]
  NotFound,
  #[class("Http")]
  #[error("Received unhandled Not Modified response.")]
  UnhandledNotModified,
  /// (Ende only.)
  #[class(inherit)]
  #[error(transparent)]
  Timeout(HttpTimeoutError),
  #[class(inherit)]
  #[error(transparent)]
  Other(JsErrorBox),
}

#[derive(Debug)]
pub enum HttpClientResponse {
  Success { body: Vec<u8> },
  NotFound,
  NotModified,
}

impl HttpClientResponse {
  pub fn into_bytes(self) -> Result<Vec<u8>, DownloadError> {
    match self {
      Self::Success { body } => Ok(body),
      Self::NotFound => Err(DownloadErrorKind::NotFound.into_box()),
      Self::NotModified => {
        Err(DownloadErrorKind::UnhandledNotModified.into_box())
      }
    }
  }

  pub fn into_maybe_bytes(self) -> Result<Option<Vec<u8>>, DownloadError> {
    match self {
      Self::Success { body } => Ok(Some(body)),
      Self::NotFound => Ok(None),
      Self::NotModified => {
        Err(DownloadErrorKind::UnhandledNotModified.into_box())
      }
    }
  }
}

#[derive(Debug)]
pub struct HttpClient {
  client: ende_fetch::Client,
  timeouts: HttpTimeouts,
}

impl HttpClient {
  // DO NOT make this public. You should always be creating one of these from
  // the HttpClientProvider
  #[cfg(test)]
  fn new(client: ende_fetch::Client) -> Self {
    Self {
      client,
      timeouts: HttpTimeouts::default(),
    }
  }

  pub fn get(&self, url: Url) -> Result<RequestBuilder, http::Error> {
    let body = ende_fetch::ReqBody::empty();
    let mut req = http::Request::new(body);
    *req.uri_mut() = url.as_str().parse()?;
    Ok(RequestBuilder {
      client: self.client.clone(),
      timeouts: self.timeouts,
      req,
    })
  }

  pub fn post(
    &self,
    url: Url,
    body: ende_fetch::ReqBody,
  ) -> Result<RequestBuilder, http::Error> {
    let mut req = http::Request::new(body);
    *req.method_mut() = http::Method::POST;
    *req.uri_mut() = url.as_str().parse()?;
    Ok(RequestBuilder {
      client: self.client.clone(),
      timeouts: self.timeouts,
      req,
    })
  }

  pub fn post_json<S>(
    &self,
    url: Url,
    ser: &S,
  ) -> Result<RequestBuilder, DownloadError>
  where
    S: serde::Serialize,
  {
    let json = ende_core::serde_json::to_vec(ser)?;
    let body = ende_fetch::ReqBody::full(json.into());
    let builder = self.post(url, body)?;
    Ok(builder.header(
      http::header::CONTENT_TYPE,
      "application/json".parse().map_err(http::Error::from)?,
    ))
  }

  pub async fn send(
    &self,
    url: &Url,
    headers: HeaderMap,
  ) -> Result<http::Response<ResBody>, SendError> {
    let body = ende_fetch::ReqBody::empty();
    let mut request = http::Request::new(body);
    *request.uri_mut() = http::Uri::try_from(url.as_str())?;
    *request.headers_mut() = headers;

    send_with_timeouts(self.client.clone(), request, self.timeouts).await
  }

  pub async fn download_text(&self, url: Url) -> Result<String, AnyError> {
    let bytes = self.download(url).await?;
    Ok(String::from_utf8(bytes)?)
  }

  pub async fn download(&self, url: Url) -> Result<Vec<u8>, DownloadError> {
    let response = self.download_inner(url, &Default::default(), None).await?;
    response.into_bytes()
  }

  pub async fn download_with_progress_and_retries(
    &self,
    url: Url,
    headers: &HeaderMap,
    progress_guard: &UpdateGuard,
  ) -> Result<HttpClientResponse, DownloadError> {
    crate::util::retry::retry(
      || self.download_inner(url.clone(), headers, Some(progress_guard)),
      |e| {
        matches!(
          e.as_kind(),
          DownloadErrorKind::BadResponse(_) | DownloadErrorKind::Fetch(_)
        )
      },
    )
    .await
  }

  pub async fn get_redirected_url(
    &self,
    url: Url,
    headers: &HeaderMap<HeaderValue>,
  ) -> Result<Url, AnyError> {
    let (_, url) = self.get_redirected_response(url, headers).await?;
    Ok(url)
  }

  async fn download_inner(
    &self,
    url: Url,
    headers: &HeaderMap<HeaderValue>,
    progress_guard: Option<&UpdateGuard>,
  ) -> Result<HttpClientResponse, DownloadError> {
    let (response, _) = self.get_redirected_response(url, headers).await?;

    if response.status() == 404 {
      return Ok(HttpClientResponse::NotFound);
    } else if response.status() == 304 {
      return Ok(HttpClientResponse::NotModified);
    } else if !response.status().is_success() {
      let status = response.status();
      let maybe_response_text = body_to_string(response).await.ok();
      return Err(
        DownloadErrorKind::BadResponse(BadResponseError {
          status_code: status,
          response_text: maybe_response_text
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        })
        .into_box(),
      );
    }

    get_response_body_with_progress(response, progress_guard)
      .await
      .map(|(_, body)| HttpClientResponse::Success { body })
      .map_err(|err| DownloadErrorKind::Other(err).into_box())
  }

  async fn get_redirected_response(
    &self,
    mut url: Url,
    headers: &HeaderMap<HeaderValue>,
  ) -> Result<(http::Response<ende_fetch::ResBody>, Url), DownloadError> {
    let mut req = self.get(url.clone())?.build();
    *req.headers_mut() = headers.clone();
    let mut response =
      send_with_timeouts(self.client.clone(), req, self.timeouts)
        .await
        .map_err(download_error_from_send)?;
    let status = response.status();
    if status.is_redirection() && status != http::StatusCode::NOT_MODIFIED {
      let mut redirect_headers = headers.clone();
      for _ in 0..5 {
        let new_url = resolve_redirect_from_response(&url, &response)?;
        let mut req = self.get(new_url.clone())?.build();

        if should_strip_auth_on_redirect(&url, &new_url) {
          redirect_headers.remove(http::header::AUTHORIZATION);
        }
        *req.headers_mut() = redirect_headers.clone();

        let new_response =
          send_with_timeouts(self.client.clone(), req, self.timeouts)
            .await
            .map_err(download_error_from_send)?;
        let status = new_response.status();
        if status.is_redirection() {
          response = new_response;
          url = new_url;
        } else {
          return Ok((new_response, new_url));
        }
      }
      Err(DownloadErrorKind::TooManyRedirects.into_box())
    } else {
      Ok((response, url))
    }
  }
}

fn download_error_from_send(err: SendError) -> DownloadError {
  match err {
    SendError::Send(err) => DownloadErrorKind::Fetch(err).into_box(),
    SendError::InvalidUri(err) => {
      DownloadErrorKind::HttpParse(http::Error::from(err)).into_box()
    }
    SendError::Timeout(err) => DownloadErrorKind::Timeout(err).into_box(),
  }
}

/// Returns true if auth headers should be stripped when redirecting from
/// `original` to `new_url`. Auth is stripped when the host or port changes,
/// or on a scheme downgrade (https -> http) to avoid leaking credentials
/// over plaintext. Same-host scheme upgrades (http -> https) are allowed.
fn should_strip_auth_on_redirect(original: &Url, new_url: &Url) -> bool {
  new_url.host() != original.host()
    || new_url.port() != original.port()
    || (original.scheme() == "https" && new_url.scheme() == "http")
}

/// The most memory reserved up front for a body of announced size.
const MAX_BODY_PREALLOCATION: usize = 8 * 1024 * 1024;

pub async fn get_response_body_with_progress(
  response: http::Response<ende_fetch::ResBody>,
  progress_guard: Option<&UpdateGuard>,
) -> Result<(HeaderMap, Vec<u8>), JsErrorBox> {
  use http_body::Body as _;
  if let Some(progress_guard) = progress_guard {
    let mut total_size = response.body().size_hint().exact();
    if total_size.is_none() {
      // `Content-Length` describes the encoded body, so it can't be used as
      // the progress total when the body was transparently decompressed.
      total_size = response
        .headers()
        .get(CONTENT_LENGTH)
        .filter(|_| !response.headers().contains_key(CONTENT_ENCODING))
        .and_then(|val| val.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    }
    if let Some(total_size) = total_size {
      progress_guard.set_total_size(total_size);
      let mut current_size = 0;
      // The total is only what the server claims, so it must not decide how
      // much memory is reserved up front.
      let mut data = Vec::with_capacity(
        total_size.min(MAX_BODY_PREALLOCATION as u64) as usize,
      );
      let (parts, body) = response.into_parts();
      let mut stream = body.into_data_stream();
      while let Some(item) = stream.next().await {
        let bytes = item?;
        current_size += bytes.len() as u64;
        progress_guard.set_position(current_size);
        data.extend_from_slice(&bytes);
      }
      return Ok((parts.headers, data));
    }
  }

  let (parts, body) = response.into_parts();
  let bytes = body.collect().await?.to_bytes();
  Ok((parts.headers, bytes.into()))
}

fn resolve_redirect_from_response<B>(
  request_url: &Url,
  response: &http::Response<B>,
) -> Result<Url, DownloadError> {
  debug_assert!(response.status().is_redirection());
  ende_cache_dir::file_fetcher::resolve_redirect_from_headers(
    request_url,
    response.headers(),
  )
  .map_err(|err| DownloadErrorKind::RedirectHeaderParse(*err).into_box())
}

pub async fn body_to_string<B>(body: B) -> Result<String, AnyError>
where
  B: http_body::Body,
  AnyError: From<B::Error>,
{
  let bytes = body.collect().await?.to_bytes();
  let s = std::str::from_utf8(&bytes)?;
  Ok(s.into())
}

pub async fn body_to_json<B, D>(body: B) -> Result<D, AnyError>
where
  B: http_body::Body,
  AnyError: From<B::Error>,
  D: serde::de::DeserializeOwned,
{
  let bytes = body.collect().await?.to_bytes();
  let val = ende_core::serde_json::from_slice(&bytes)?;
  Ok(val)
}

pub struct RequestBuilder {
  client: ende_fetch::Client,
  timeouts: HttpTimeouts,
  req: http::Request<ende_fetch::ReqBody>,
}

impl RequestBuilder {
  pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
    self.req.headers_mut().append(name, value);
    self
  }

  pub async fn send(
    self,
  ) -> Result<http::Response<ende_fetch::ResBody>, AnyError> {
    send_with_timeouts(self.client, self.req, self.timeouts)
      .await
      .map_err(Into::into)
  }

  pub fn build(self) -> http::Request<ende_fetch::ReqBody> {
    self.req
  }
}

#[allow(clippy::print_stdout, reason = "test code")]
#[allow(clippy::print_stderr, reason = "test code")]
#[cfg(test)]
mod test {
  use std::collections::HashSet;
  use std::hash::RandomState;

  use ende_runtime::ende_tls::rustls::RootCertStore;
  use tokio::io::AsyncReadExt;
  use tokio::io::AsyncWriteExt;
  use tokio::net::TcpListener;

  use super::*;

  #[tokio::test]
  async fn test_http_client_download_redirect() {
    let _http_server_guard = test_util::http_server();
    let client = HttpClientProvider::new(None, None).get_or_create().unwrap();

    // make a request to the redirect server
    let text = client
      .download_text(
        Url::parse("http://localhost:4546/subdir/redirects/redirect1.js")
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(text, "export const redirect = 1;\n");

    // now make one to the infinite redirects server
    let err = client
      .download_text(
        Url::parse("http://localhost:4549/subdir/redirects/redirect1.js")
          .unwrap(),
      )
      .await
      .err()
      .unwrap();
    assert_eq!(err.to_string(), "Too many redirects.");
  }

  async fn read_request(
    stream: &mut tokio::net::TcpStream,
  ) -> (String, Option<String>) {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    loop {
      let count = stream.read(&mut buffer).await.unwrap();
      assert_ne!(count, 0, "connection closed before request headers");
      request.extend_from_slice(&buffer[..count]);
      if request.windows(4).any(|window| window == b"\r\n\r\n") {
        break;
      }
    }

    let request = String::from_utf8(request).unwrap();
    let path = request
      .lines()
      .next()
      .and_then(|line| line.split_whitespace().nth(1))
      .unwrap()
      .to_string();
    let authorization = request.lines().find_map(|line| {
      let (name, value) = line.split_once(':')?;
      name
        .eq_ignore_ascii_case("authorization")
        .then(|| value.trim().to_string())
    });
    (path, authorization)
  }

  #[tokio::test]
  async fn test_http_client_redirect_does_not_restore_auth() {
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source_addr = source_listener.local_addr().unwrap();
    let destination_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination_addr = destination_listener.local_addr().unwrap();

    let source_server = tokio::spawn(async move {
      let requests = [
        ("/start", format!("http://{source_addr}/same")),
        ("/same", format!("http://{destination_addr}/first")),
      ];
      let mut auth_headers = Vec::new();
      for (expected_path, location) in requests {
        let (mut stream, _) = source_listener.accept().await.unwrap();
        let (path, authorization) = read_request(&mut stream).await;
        assert_eq!(path, expected_path);
        auth_headers.push(authorization);
        stream
          .write_all(
            format!(
              "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
          )
          .await
          .unwrap();
      }
      auth_headers
    });

    let destination_server = tokio::spawn(async move {
      let mut auth_headers = Vec::new();
      for expected_path in ["/first", "/last"] {
        let (mut stream, _) = destination_listener.accept().await.unwrap();
        let (path, authorization) = read_request(&mut stream).await;
        assert_eq!(path, expected_path);
        auth_headers.push(authorization);
        let response = if path == "/first" {
          format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{destination_addr}/last\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
          )
        } else {
          "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
            .to_string()
        };
        stream.write_all(response.as_bytes()).await.unwrap();
      }
      auth_headers
    });

    let client = HttpClientProvider::new(None, None).get_or_create().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
      http::header::AUTHORIZATION,
      HeaderValue::from_static("Bearer test-token"),
    );
    let (response, url) = client
      .get_redirected_response(
        Url::parse(&format!("http://{source_addr}/start")).unwrap(),
        &headers,
      )
      .await
      .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(url.as_str(), format!("http://{destination_addr}/last"));
    assert_eq!(
      source_server.await.unwrap(),
      [
        Some("Bearer test-token".to_string()),
        Some("Bearer test-token".to_string())
      ]
    );
    assert_eq!(destination_server.await.unwrap(), [None, None]);
  }

  #[tokio::test]
  async fn test_fetch_with_cafile_string() {
    let _http_server_guard = test_util::http_server();
    let url = Url::parse("https://localhost:5545/assets/fixture.json").unwrap();

    let client = HttpClient::new(
      create_http_client(
        ENDE_VERSION_INFO.user_agent,
        CreateHttpClientOptions {
          ca_certs: vec![
            std::fs::read(test_util::testdata_path().join("tls/RootCA.pem"))
              .unwrap(),
          ],
          ..Default::default()
        },
      )
      .unwrap(),
    );
    let response = client.send(&url, Default::default()).await.unwrap();
    assert!(response.status().is_success());
    let (parts, body) = response.into_parts();
    let headers = parts.headers;
    let body = body.collect().await.unwrap().to_bytes();
    assert!(!body.is_empty());
    assert_eq!(headers.get("content-type").unwrap(), "application/json");
    assert_eq!(headers.get("etag"), None);
    assert_eq!(headers.get("x-typescript-types"), None);
  }

  static PUBLIC_HTTPS_URLS: &[&str] = &[
    "https://deno.com/",
    "https://example.com/",
    "https://github.com/",
    "https://www.w3.org/",
  ];

  /// This test depends on external servers, so we need to be careful to avoid mistaking an offline machine with a
  /// test failure.
  #[tokio::test]
  async fn test_fetch_with_default_certificate_store() {
    let urls: HashSet<_, RandomState> =
      HashSet::from_iter(PUBLIC_HTTPS_URLS.iter());

    // Rely on the randomization of hashset iteration
    for url in urls {
      // Relies on external http server with a valid mozilla root CA cert.
      let url = Url::parse(url).unwrap();
      eprintln!("Attempting to fetch {url}...");

      let client = HttpClient::new(
        create_http_client(
          ENDE_VERSION_INFO.user_agent,
          CreateHttpClientOptions::default(),
        )
        .unwrap(),
      );

      let result = client.send(&url, Default::default()).await;
      match result {
        Ok(response) if response.status().is_success() => {
          return; // success
        }
        _ => {
          // keep going
        }
      }
    }

    // Use 1.1.1.1 and 8.8.8.8 as our last-ditch internet check
    if std::net::TcpStream::connect("8.8.8.8:80").is_err()
      && std::net::TcpStream::connect("1.1.1.1:80").is_err()
    {
      return;
    }

    panic!(
      "None of the expected public URLs were available but internet appears to be available"
    );
  }

  #[tokio::test]
  async fn test_fetch_with_empty_certificate_store() {
    let root_cert_store = RootCertStore::empty();
    let urls: HashSet<_, RandomState> =
      HashSet::from_iter(PUBLIC_HTTPS_URLS.iter());

    // Rely on the randomization of hashset iteration
    let url = urls.into_iter().next().unwrap();
    // Relies on external http server with a valid mozilla root CA cert.
    let url = Url::parse(url).unwrap();
    eprintln!("Attempting to fetch {url}...");

    let client = HttpClient::new(
      create_http_client(
        ENDE_VERSION_INFO.user_agent,
        CreateHttpClientOptions {
          root_cert_store: Some(root_cert_store),
          ..Default::default()
        },
      )
      .unwrap(),
    );

    let result = client.send(&url, HeaderMap::new()).await;
    assert!(result.is_err() || !result.unwrap().status().is_success());
  }

  #[tokio::test]
  async fn test_fetch_with_cafile_gzip() {
    let _http_server_guard = test_util::http_server();
    let url =
      Url::parse("https://localhost:5545/run/import_compression/gziped")
        .unwrap();
    let client = HttpClient::new(
      create_http_client(
        ENDE_VERSION_INFO.user_agent,
        CreateHttpClientOptions {
          ca_certs: vec![
            std::fs::read(
              test_util::testdata_path()
                .join("tls/RootCA.pem")
                .to_string(),
            )
            .unwrap(),
          ],
          ..Default::default()
        },
      )
      .unwrap(),
    );
    let response = client.send(&url, Default::default()).await.unwrap();
    assert!(response.status().is_success());
    let (parts, body) = response.into_parts();
    let headers = parts.headers;
    let body = body.collect().await.unwrap().to_bytes().to_vec();
    assert_eq!(String::from_utf8(body).unwrap(), "console.log('gzip')");
    assert_eq!(
      headers.get("content-type").unwrap(),
      "application/javascript"
    );
    assert_eq!(headers.get("etag"), None);
    assert_eq!(headers.get("x-typescript-types"), None);
  }

  #[tokio::test]
  async fn test_fetch_with_cafile_with_etag() {
    let _http_server_guard = test_util::http_server();
    let url = Url::parse("https://localhost:5545/etag_script.ts").unwrap();
    let client = HttpClient::new(
      create_http_client(
        ENDE_VERSION_INFO.user_agent,
        CreateHttpClientOptions {
          ca_certs: vec![
            std::fs::read(
              test_util::testdata_path()
                .join("tls/RootCA.pem")
                .to_string(),
            )
            .unwrap(),
          ],
          ..Default::default()
        },
      )
      .unwrap(),
    );
    let response = client.send(&url, Default::default()).await.unwrap();
    assert!(response.status().is_success());
    let (parts, body) = response.into_parts();
    let headers = parts.headers;
    let body = body.collect().await.unwrap().to_bytes().to_vec();
    assert!(!body.is_empty());
    assert_eq!(String::from_utf8(body).unwrap(), "console.log('etag')");
    assert_eq!(
      headers.get("content-type").unwrap(),
      "application/typescript"
    );
    assert_eq!(headers.get("etag").unwrap(), "33a64df551425fcc55e");
    assert_eq!(headers.get("x-typescript-types"), None);

    let mut headers = HeaderMap::new();
    headers.insert("If-None-Match", "33a64df551425fcc55e".parse().unwrap());
    let res = client.send(&url, headers).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
  }

  #[tokio::test]
  async fn test_fetch_with_cafile_brotli() {
    let _http_server_guard = test_util::http_server();
    let url =
      Url::parse("https://localhost:5545/run/import_compression/brotli")
        .unwrap();
    let client = HttpClient::new(
      create_http_client(
        ENDE_VERSION_INFO.user_agent,
        CreateHttpClientOptions {
          ca_certs: vec![
            std::fs::read(
              test_util::testdata_path()
                .join("tls/RootCA.pem")
                .to_string(),
            )
            .unwrap(),
          ],
          ..Default::default()
        },
      )
      .unwrap(),
    );
    let response = client.send(&url, Default::default()).await.unwrap();
    assert!(response.status().is_success());
    let (parts, body) = response.into_parts();
    let headers = parts.headers;
    let body = body.collect().await.unwrap().to_bytes().to_vec();
    assert!(!body.is_empty());
    assert_eq!(String::from_utf8(body).unwrap(), "console.log('brotli');");
    assert_eq!(
      headers.get("content-type").unwrap(),
      "application/javascript"
    );
    assert_eq!(headers.get("etag"), None);
    assert_eq!(headers.get("x-typescript-types"), None);
  }

  #[test]
  fn test_should_strip_auth_on_redirect() {
    // http -> https same host: safe upgrade, retain auth
    assert!(!should_strip_auth_on_redirect(
      &Url::parse("http://npm.pkg.github.com/package").unwrap(),
      &Url::parse("https://npm.pkg.github.com/package").unwrap(),
    ));

    // same origin: retain auth
    assert!(!should_strip_auth_on_redirect(
      &Url::parse("https://registry.example.com/a").unwrap(),
      &Url::parse("https://registry.example.com/b").unwrap(),
    ));

    // different host: strip auth
    assert!(should_strip_auth_on_redirect(
      &Url::parse("https://registry.example.com/package").unwrap(),
      &Url::parse("https://other.example.com/package").unwrap(),
    ));

    // different port: strip auth
    assert!(should_strip_auth_on_redirect(
      &Url::parse("https://registry.example.com:8080/package").unwrap(),
      &Url::parse("https://registry.example.com:9090/package").unwrap(),
    ));

    // https -> http same host: scheme downgrade, strip auth
    assert!(should_strip_auth_on_redirect(
      &Url::parse("https://npm.pkg.github.com/package").unwrap(),
      &Url::parse("http://npm.pkg.github.com/package").unwrap(),
    ));
  }

  // (Ende only.) Answers each connection by running `respond` on it, after
  // reading the request.
  async fn local_server<F, Fut>(respond: F) -> Url
  where
    F: Fn(tokio::net::TcpStream) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
  {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
      loop {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_request(&mut stream).await;
        tokio::spawn(respond(stream));
      }
    });
    Url::parse(&format!("http://127.0.0.1:{port}/file")).unwrap()
  }

  fn client_with_timeouts(seconds: u64) -> HttpClient {
    HttpClientProvider::new(None, None)
      .with_timeouts(HttpTimeouts::from_seconds(Some(seconds)))
      .get_or_create()
      .unwrap()
  }

  #[test]
  fn redacted_url_drops_secrets() {
    let url =
      Url::parse("https://user:pass@jsr.test:8443/@x/a/meta.json?token=t#f")
        .unwrap();
    assert_eq!(
      redacted_url(&url).as_str(),
      "https://jsr.test:8443/@x/a/meta.json"
    );
    assert_eq!(
      redacted_url_text("http://u:p@127.0.0.1:1/mod.ts?k=v"),
      "http://127.0.0.1:1/mod.ts"
    );
    assert_eq!(redacted_url_text("not a url?k=v"), "not a url");
  }

  #[test]
  fn http_timeouts_from_seconds() {
    assert_eq!(HttpTimeouts::from_seconds(None), HttpTimeouts::DEFAULT);
    assert_eq!(
      HttpTimeouts::DEFAULT,
      HttpTimeouts {
        connect: Some(Duration::from_secs(30)),
        read_idle: Some(Duration::from_secs(60)),
      }
    );
    assert_eq!(
      HttpTimeouts::from_seconds(Some(0)),
      HttpTimeouts {
        connect: None,
        read_idle: None,
      }
    );
    assert_eq!(
      HttpTimeouts::from_seconds(Some(u64::MAX)),
      HttpTimeouts {
        connect: Some(Duration::from_secs(365 * 24 * 60 * 60)),
        read_idle: Some(Duration::from_secs(365 * 24 * 60 * 60)),
      }
    );
    assert_eq!(
      HttpTimeouts::from_seconds(Some(5)),
      HttpTimeouts {
        connect: Some(Duration::from_secs(5)),
        read_idle: Some(Duration::from_secs(5)),
      }
    );
  }

  #[tokio::test]
  async fn times_out_waiting_for_the_response() {
    let url = local_server(|stream| async move {
      // never answer
      tokio::time::sleep(Duration::from_secs(60)).await;
      drop(stream);
    })
    .await;
    let err = client_with_timeouts(1)
      .download(url.clone())
      .await
      .unwrap_err();
    assert!(
      matches!(err.as_kind(), DownloadErrorKind::Timeout(_)),
      "{err:?}"
    );
    assert_eq!(
      err.to_string(),
      format!(
        "No response within 1s from {url}. Wait longer with --http-timeout=<seconds> or ENDE_HTTP_TIMEOUT (0 waits forever)."
      )
    );
  }

  #[tokio::test]
  async fn times_out_when_the_body_stops() {
    let url = local_server(|mut stream| async move {
      stream
        .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nhalf")
        .await
        .unwrap();
      tokio::time::sleep(Duration::from_secs(60)).await;
    })
    .await;
    let err = client_with_timeouts(1)
      .download(url.clone())
      .await
      .unwrap_err();
    let expected = format!("No data within 1s while downloading {url}.");
    assert!(err.to_string().contains(&expected), "{err}");
  }

  // The idle limit is per piece of data, not for the whole download.
  #[tokio::test]
  async fn a_slow_but_steady_body_is_not_cut_off() {
    let url = local_server(|mut stream| async move {
      stream
        .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\n")
        .await
        .unwrap();
      for byte in b"hello" {
        tokio::time::sleep(Duration::from_millis(400)).await;
        stream.write_all(&[*byte]).await.unwrap();
      }
    })
    .await;
    let body = client_with_timeouts(1).download(url).await.unwrap();
    assert_eq!(body, b"hello");
  }

  // `Content-Length` is only a claim by the server; it must not decide how
  // much memory is reserved up front.
  #[tokio::test]
  async fn a_huge_content_length_does_not_abort() {
    let frames = vec![Ok::<_, JsErrorBox>(http_body::Frame::data(
      Bytes::from_static(b"ok"),
    ))];
    let body = BodyExt::boxed(http_body_util::StreamBody::new(
      ende_core::futures::stream::iter(frames),
    ));
    let mut response = http::Response::new(body);
    response.headers_mut().insert(
      CONTENT_LENGTH,
      HeaderValue::from_str(&u64::MAX.to_string()).unwrap(),
    );
    let progress_bar = crate::util::progress_bar::ProgressBar::new(
      crate::util::progress_bar::ProgressBarStyle::TextOnly,
    );
    let guard = progress_bar.update("test");
    let (_, data) = get_response_body_with_progress(response, Some(&guard))
      .await
      .unwrap();
    assert_eq!(data, b"ok");
  }
}
