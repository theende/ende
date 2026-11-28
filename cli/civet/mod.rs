// Copyright 2018-2026 the Ende authors. MIT license.

//! Loads a `.civet` file with an installed Civet compiler.
//!
//! Civet is not vendored. Like Civet's own optional TypeScript peer, the
//! compiler is expected on the machine:
//!
//! - `ENDE_CIVET` names the compiler bundle, its `dist/` directory, or the
//!   Civet package directory.
//! - otherwise `<ancestor>/node_modules/@danielx/civet/dist/browser.min.js`
//!   is searched from the current directory upward.
//! - otherwise a `civet` executable on `PATH` is resolved and its sibling
//!   `dist/browser.min.js` is used.
//!
//! The browser build is loaded into a dedicated `ende_core` runtime rather
//! than into Node: it is plain JavaScript, it needs no Node globals, and one
//! runtime amortizes the compiler's start-up across every module.
//!
//! Compilation is synchronous (`sync: true`). Civet's synchronous mode cannot
//! evaluate `comptime` that awaits, so async `comptime` is not supported yet.
//! The compiler runtime has no Ende ops or permissions, so `comptime` code has
//! no capabilities.

pub mod lint;

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use ende_core::JsRuntime;
use ende_core::RuntimeOptions;
use ende_core::serde::Deserialize;
use ende_core::serde_json;
use ende_core::serde_json::Value;
use ende_core::v8;
use tokio::sync::mpsc;
use tokio::sync::oneshot;

const BUNDLE_NAME: &str = "browser.min.js";

#[derive(Debug, Clone)]
pub struct CivetOptions {
  /// Strip types and emit JavaScript instead of TypeScript.
  pub js: bool,
  /// `parseOptions` passed to `Civet.compile`. Source directives still win
  /// where Civet allows them to.
  pub parse_options: Value,
}

impl Default for CivetOptions {
  fn default() -> Self {
    Self {
      js: false,
      parse_options: Value::Object(Default::default()),
    }
  }
}

#[derive(Debug)]
pub struct CivetOutput {
  pub code: String,
}

#[derive(Debug, thiserror::Error, deno_error::JsError)]
#[class(type)]
#[error("{message}")]
pub struct CivetError {
  pub message: String,
}

impl CivetError {
  fn new(message: impl Into<String>) -> Self {
    Self {
      message: message.into(),
    }
  }
}

/// Resolves and lazily starts the compiler. A project without `.civet` files
/// never touches it.
pub struct CivetResolver {
  start_dir: PathBuf,
  compiler: OnceLock<Result<Arc<CivetCompiler>, String>>,
}

impl CivetResolver {
  pub fn new(start_dir: PathBuf) -> Self {
    Self {
      start_dir,
      compiler: OnceLock::new(),
    }
  }

  pub fn compiler(&self) -> Result<Arc<CivetCompiler>, CivetError> {
    let compiler = self.compiler.get_or_init(|| {
      let bundle = find_bundle(&self.start_dir)?;
      CivetCompiler::start(bundle).map(Arc::new)
    });
    compiler.clone().map_err(CivetError::new)
  }
}

struct CompileRequest {
  source: String,
  filename: String,
  options: CivetOptions,
  response: oneshot::Sender<Result<CivetOutput, CivetError>>,
}

pub struct CivetCompiler {
  sender: mpsc::UnboundedSender<CompileRequest>,
}

impl CivetCompiler {
  fn start(bundle: PathBuf) -> Result<Self, String> {
    let source = std::fs::read_to_string(&bundle).map_err(|err| {
      format!(
        "Failed reading Civet compiler \"{}\": {err}",
        bundle.display()
      )
    })?;
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let (ready_sender, ready_receiver) = std::sync::mpsc::channel();
    let thread_bundle = bundle.clone();
    std::thread::Builder::new()
      .name("ende-civet".to_string())
      .spawn(move || {
        let tokio_runtime = match tokio::runtime::Builder::new_current_thread()
          .enable_all()
          .build()
        {
          Ok(runtime) => runtime,
          Err(err) => {
            let _ = ready_sender.send(Err(format!(
              "Failed starting a Tokio runtime for Civet: {err}"
            )));
            return;
          }
        };
        let _enter = tokio_runtime.enter();
        let mut runtime = JsRuntime::new(RuntimeOptions {
          extensions: ende_runtime::snapshot_info::get_extensions_in_snapshot(),
          startup_snapshot: ende_snapshots::CLI_SNAPSHOT,
          residual_lazy_esm_sources: ende_snapshots::RESIDUAL_LAZY_ESM,
          residual_lazy_js_sources: ende_snapshots::RESIDUAL_LAZY_JS,
          ..Default::default()
        });
        log::debug!("Civet compiler runtime created");
        if let Err(err) = runtime.execute_script("civet:browser", source) {
          let _ = ready_sender.send(Err(format!(
            "Failed evaluating Civet compiler \"{}\": {err}",
            thread_bundle.display()
          )));
          return;
        }
        log::debug!("Civet compiler evaluated");
        let _ = ready_sender.send(Ok(()));
        while let Some(request) = receiver.blocking_recv() {
          let result =
            compile_in_runtime(&tokio_runtime, &mut runtime, &request);
          let _ = request.response.send(result);
        }
      })
      .map_err(|err| {
        format!("Failed starting the Civet compiler thread: {err}")
      })?;

    match ready_receiver.recv() {
      Ok(Ok(())) => {}
      Ok(Err(err)) => return Err(err),
      Err(_) => {
        return Err(
          "The Civet compiler thread stopped during start-up".to_string(),
        );
      }
    }
    Ok(Self { sender })
  }

  pub async fn compile(
    &self,
    source: String,
    filename: String,
    options: CivetOptions,
  ) -> Result<CivetOutput, CivetError> {
    let (response, receiver) = oneshot::channel();
    self
      .sender
      .send(CompileRequest {
        source,
        filename,
        options,
        response,
      })
      .map_err(|_| {
        CivetError::new("The Civet compiler thread is not running")
      })?;
    receiver
      .await
      .map_err(|_| CivetError::new("The Civet compiler did not answer"))?
  }
}

fn compile_in_runtime(
  tokio_runtime: &tokio::runtime::Runtime,
  runtime: &mut JsRuntime,
  request: &CompileRequest,
) -> Result<CivetOutput, CivetError> {
  let source = serde_json::to_string(&request.source).map_err(|err| {
    CivetError::new(format!("Failed encoding Civet source: {err}"))
  })?;
  let filename = serde_json::to_string(&request.filename).map_err(|err| {
    CivetError::new(format!("Failed encoding Civet filename: {err}"))
  })?;
  let parse_options = serde_json::to_string(&request.options.parse_options)
    .map_err(|err| {
      CivetError::new(format!("Failed encoding Civet options: {err}"))
    })?;
  let js = request.options.js;

  let script = format!(
    r#"(() => {{
  try {{
    const result = Civet.compile({source}, {{
      sync: true,
      js: {js},
      filename: {filename},
      parseOptions: {parse_options},
    }});
    return JSON.stringify({{ ok: true, code: result }});
  }} catch (error) {{
    const errors = error && error.errors ? error.errors : [error];
    return JSON.stringify({{
      ok: false,
      errors: errors.map((e) => ({{
        message: String((e && e.message) || e),
        filename: e && e.filename,
        line: e && e.line,
        column: e && e.column,
        header: e && e.header,
        body: e && e.body,
      }})),
    }});
  }}
}})()"#
  );

  let global = runtime
    .execute_script("civet:compile", script)
    .map_err(|err| CivetError::new(format!("Civet compile failed: {err}")))?;
  let resolved = tokio_runtime
    .block_on(runtime.resolve(global))
    .map_err(|err| CivetError::new(format!("Civet compile failed: {err}")))?;
  let text = {
    ende_core::scope!(scope, runtime);
    v8::Local::new(scope, &resolved).to_rust_string_lossy(scope)
  };
  let raw: RawCompileResult = serde_json::from_str(&text).map_err(|err| {
    CivetError::new(format!("Invalid Civet compiler response: {err}"))
  })?;

  if raw.ok {
    Ok(CivetOutput {
      code: raw.code.unwrap_or_default(),
    })
  } else {
    Err(diagnostic_error(&raw.errors.unwrap_or_default()))
  }
}

#[derive(Debug, Deserialize)]
struct RawCompileResult {
  ok: bool,
  #[serde(default)]
  code: Option<String>,
  #[serde(default)]
  errors: Option<Vec<RawDiagnostic>>,
}

#[derive(Debug, Deserialize)]
struct RawDiagnostic {
  #[serde(default)]
  message: Option<String>,
  #[serde(default)]
  filename: Option<String>,
  #[serde(default)]
  line: Option<Value>,
  #[serde(default)]
  column: Option<Value>,
  #[serde(default)]
  header: Option<String>,
  #[serde(default)]
  body: Option<String>,
}

fn diagnostic_error(errors: &[RawDiagnostic]) -> CivetError {
  let Some(first) = errors.first() else {
    return CivetError::new("Civet failed to compile the module");
  };
  let mut message = first.message.clone().unwrap_or_default();
  if message.trim().is_empty() {
    message = first.header.clone().unwrap_or_default();
  }
  if let (Some(filename), Some(line)) = (&first.filename, &first.line)
    && !message.contains(filename)
  {
    let mut prefix = format!("{filename}:{}", display_json(line));
    if let Some(column) = &first.column {
      prefix.push(':');
      prefix.push_str(&display_json(column));
    }
    prefix.push(' ');
    prefix.push_str(&message);
    message = prefix;
  }
  if message.trim().is_empty() {
    message.push_str("Civet failed to compile the module");
  }
  if let Some(body) = &first.body
    && !message.contains(body)
  {
    message.push('\n');
    message.push_str(body);
  }
  CivetError::new(message)
}

fn display_json(value: &Value) -> String {
  match value {
    Value::String(text) => text.clone(),
    value => value.to_string(),
  }
}

fn find_bundle(start_dir: &Path) -> Result<PathBuf, String> {
  if let Some(configured) = std::env::var_os("ENDE_CIVET") {
    let configured = PathBuf::from(configured);
    if let Some(bundle) = bundle_from_path(&configured) {
      return Ok(bundle);
    }
    return Err(format!(
      "ENDE_CIVET=\"{}\" does not name a Civet compiler bundle (expected `{BUNDLE_NAME}` or a directory holding it)",
      configured.display()
    ));
  }

  let mut dir = Some(start_dir);
  while let Some(current) = dir {
    let candidate = current
      .join("node_modules")
      .join("@danielx")
      .join("civet")
      .join("dist")
      .join(BUNDLE_NAME);
    if candidate.is_file() {
      return Ok(candidate);
    }
    dir = current.parent();
  }

  if let Some(paths) = std::env::var_os("PATH") {
    for directory in std::env::split_paths(&paths) {
      for name in ["civet", "civet.exe", "civet.cmd"] {
        let executable = directory.join(name);
        if executable.is_file()
          && let Some(bundle) = bundle_from_path(&executable)
        {
          return Ok(bundle);
        }
      }
    }
  }

  Err(format!(
    "Civet is not installed: no `{}` found under `{}` or on PATH. Install `@danielx/civet`, or point ENDE_CIVET at its `dist/` directory or `{}` file.",
    BUNDLE_NAME,
    start_dir.display(),
    BUNDLE_NAME
  ))
}

fn bundle_from_path(path: &Path) -> Option<PathBuf> {
  let path = crate::util::fs::canonicalize_path(path)
    .unwrap_or_else(|_| path.to_path_buf());
  if path.is_file() && path.file_name().is_some_and(|name| name == BUNDLE_NAME)
  {
    return Some(path);
  }
  let candidates = [
    path.join(BUNDLE_NAME),
    path.join("dist").join(BUNDLE_NAME),
    path
      .parent()
      .map(|parent| parent.join(BUNDLE_NAME))
      .unwrap_or_default(),
    path
      .parent()
      .and_then(Path::parent)
      .map(|parent| parent.join("dist").join(BUNDLE_NAME))
      .unwrap_or_default(),
  ];
  candidates.into_iter().find(|candidate| candidate.is_file())
}
