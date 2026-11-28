// Copyright 2018-2026 the Ende authors. MIT license.

//! Routes an LSP session between Ende's language server and Civet's own
//! language server (`civet-lsp --stdio`).
//!
//! Ende keeps handling TypeScript/JavaScript and workspace requests; any
//! request or notification whose document URI ends in `.civet` goes to Civet.
//! Messages from both servers flow back to the client, so diagnostics, hover,
//! completion, and the rest of Civet's LSP are available without reimplementing
//! them.

use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use ende_core::anyhow::Context as _;
use ende_core::anyhow::anyhow;
use ende_core::error::AnyError;
use ende_core::serde_json::Value;
use ende_core::serde_json::json;
use tokio::io::AsyncBufRead;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::io::BufWriter;
use tokio::process::ChildStdin;
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Server {
  Ende,
  Civet,
}

struct Child {
  stdin: Arc<Mutex<BufWriter<ChildStdin>>>,
  messages: mpsc::UnboundedReceiver<Value>,
}

impl Child {
  async fn send(&self, message: &Value) -> Result<(), AnyError> {
    let mut stdin = self.stdin.lock().await;
    write_message(&mut *stdin, message).await
  }
}

/// Starts the proxy. `civet_lsp` is the Civet LSP entry point; `.js` files are
/// run with `node`, everything else is executed directly.
pub async fn run(civet_lsp: PathBuf) -> Result<(), AnyError> {
  let mut client_in = BufReader::new(tokio::io::stdin());
  let mut client_out = tokio::io::stdout();

  let Some(initialize) = read_message(&mut client_in).await? else {
    return Ok(());
  };
  if initialize.get("method").and_then(Value::as_str) != Some("initialize") {
    return Err(anyhow!(
      "Expected the first LSP message to be `initialize`, got: {initialize}"
    ));
  }

  let mut ende = spawn_ende().await?;
  let mut civet = spawn_civet(civet_lsp).await?;

  let initialize_id = initialize.get("id").cloned().unwrap_or(Value::Null);
  let ende_init_id = json!("__ende_civet_proxy_ende_init");
  let civet_init_id = json!("__ende_civet_proxy_civet_init");
  ende
    .send(&with_id(&initialize, ende_init_id.clone()))
    .await?;
  civet
    .send(&with_id(&initialize, civet_init_id.clone()))
    .await?;

  let mut ende_result = None;
  let mut civet_result = None;
  let mut buffered = Vec::new();
  while ende_result.is_none() || civet_result.is_none() {
    tokio::select! {
      message = ende.messages.recv() => {
        let Some(message) = message else {
          return Err(anyhow!("Ende language server stopped during initialize"));
        };
        if message.get("id") == Some(&ende_init_id) {
          ende_result = Some(message.get("result").cloned().unwrap_or(Value::Null));
        } else {
          buffered.push(message);
        }
      }
      message = civet.messages.recv() => {
        let Some(message) = message else {
          return Err(anyhow!("Civet language server stopped during initialize"));
        };
        if message.get("id") == Some(&civet_init_id) {
          civet_result = Some(message.get("result").cloned().unwrap_or(Value::Null));
        } else {
          buffered.push(message);
        }
      }
    }
  }

  let mut result = ende_result.unwrap_or_else(|| json!({}));
  if let Some(civet) = civet_result {
    merge_json(&mut result, civet);
  }
  write_message(
    &mut client_out,
    &json!({ "jsonrpc": "2.0", "id": initialize_id, "result": result }),
  )
  .await?;
  for message in buffered {
    write_message(&mut client_out, &message).await?;
  }

  let mut pending_client_responses: HashMap<Value, (Server, Value)> =
    HashMap::new();
  let mut ignored_ids = std::collections::HashSet::new();
  let mut next_proxy_id = 0u64;

  loop {
    tokio::select! {
      message = read_message(&mut client_in) => {
        let Some(message) = message? else { break };
        if let Some(method) = message.get("method").and_then(Value::as_str) {
          match method {
            "exit" => {
              let _ = ende.send(&message).await;
              let _ = civet.send(&message).await;
              break;
            }
            "shutdown" => {
              // Both servers need to shut down, but the client gets one response.
              let id = message.get("id").cloned().unwrap_or(Value::Null);
              let ende_id = json!("__ende_civet_proxy_shutdown_ende");
              let civet_id = json!("__ende_civet_proxy_shutdown_civet");
              ignored_ids.insert(ende_id.clone());
              ignored_ids.insert(civet_id.clone());
              ende.send(&with_id(&message, ende_id)).await?;
              civet.send(&with_id(&message, civet_id)).await?;
              write_message(
                &mut client_out,
                &json!({ "jsonrpc": "2.0", "id": id, "result": null }),
              ).await?;
            }
            _ => {
              if message.get("id").is_some() {
                let target = if is_civet_uri(&message) { Server::Civet } else { Server::Ende };
                let child = match target { Server::Ende => &ende, Server::Civet => &civet };
                child.send(&message).await?;
              } else if is_broadcast_notification(method) {
                ende.send(&message).await?;
                civet.send(&message).await?;
              } else {
                let target = if is_civet_uri(&message) { Server::Civet } else { Server::Ende };
                let child = match target { Server::Ende => &ende, Server::Civet => &civet };
                child.send(&message).await?;
              }
            }
          }
        } else if let Some(id) = message.get("id")
          && let Some((server, original_id)) =
            pending_client_responses.remove(id)
        {
          let response = with_id(&message, original_id);
          let child = match server {
            Server::Ende => &ende,
            Server::Civet => &civet,
          };
          child.send(&response).await?;
        }
      }
      message = ende.messages.recv() => {
        let Some(message) = message else { return Err(anyhow!("Ende language server stopped")) };
        if message.get("id").is_some_and(|id| ignored_ids.contains(id)) {
          // Internal shutdown response.
        } else if message.get("method").is_some() && message.get("id").is_some() {
          let original_id = message.get("id").cloned().unwrap_or(Value::Null);
          next_proxy_id += 1;
          let proxy_id = Value::String(format!("__ende_civet_proxy_{next_proxy_id}"));
          pending_client_responses.insert(proxy_id.clone(), (Server::Ende, original_id));
          write_message(&mut client_out, &with_id(&message, proxy_id)).await?;
        } else {
          write_message(&mut client_out, &message).await?;
        }
      }
      message = civet.messages.recv() => {
        let Some(message) = message else { return Err(anyhow!("Civet language server stopped")) };
        if message.get("id").is_some_and(|id| ignored_ids.contains(id)) {
          // Internal shutdown response.
        } else if message.get("method").is_some() && message.get("id").is_some() {
          let original_id = message.get("id").cloned().unwrap_or(Value::Null);
          next_proxy_id += 1;
          let proxy_id = Value::String(format!("__ende_civet_proxy_{next_proxy_id}"));
          pending_client_responses.insert(proxy_id.clone(), (Server::Civet, original_id));
          write_message(&mut client_out, &with_id(&message, proxy_id)).await?;
        } else {
          write_message(&mut client_out, &message).await?;
        }
      }
    }
  }

  Ok(())
}

async fn spawn_ende() -> Result<Child, AnyError> {
  let exe = std::env::current_exe()
    .context("Failed to find the Ende executable for the language server")?;
  let mut command = Command::new(exe);
  command
    .arg("lsp")
    .env("ENDE_LSP_INTERNAL", "1")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::inherit());
  spawn(command).await
}

async fn spawn_civet(path: PathBuf) -> Result<Child, AnyError> {
  let path = crate::util::fs::canonicalize_path(&path).unwrap_or(path);
  let mut command = if matches!(
    path.extension().and_then(|ext| ext.to_str()),
    Some("js" | "mjs" | "cjs")
  ) {
    let mut command = Command::new(js_runtime());
    command.arg(&path);
    command
  } else {
    Command::new(path)
  };
  command
    .arg("--stdio")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::inherit());
  spawn(command).await
}

async fn spawn(mut command: Command) -> Result<Child, AnyError> {
  let mut process =
    command.spawn().context("Failed to start language server")?;
  let stdin = process
    .stdin
    .take()
    .context("Language server has no stdin")?;
  let stdout = process
    .stdout
    .take()
    .context("Language server has no stdout")?;
  let (sender, messages) = mpsc::unbounded_channel();
  tokio::spawn(async move {
    let mut reader = BufReader::new(stdout);
    loop {
      match read_message(&mut reader).await {
        Ok(Some(message)) => {
          if sender.send(message).is_err() {
            break;
          }
        }
        Ok(None) => break,
        Err(_) => break,
      }
    }
    let _ = process.wait().await;
  });
  Ok(Child {
    stdin: Arc::new(Mutex::new(BufWriter::new(stdin))),
    messages,
  })
}

fn with_id(message: &Value, id: Value) -> Value {
  let mut message = message.clone();
  if let Some(object) = message.as_object_mut() {
    object.insert("id".to_string(), id);
  }
  message
}

fn is_civet_uri(message: &Value) -> bool {
  message
    .pointer("/params/textDocument/uri")
    .or_else(|| message.pointer("/params/uri"))
    .or_else(|| message.pointer("/params/item/uri"))
    .and_then(Value::as_str)
    .is_some_and(|uri| uri.to_ascii_lowercase().ends_with(".civet"))
}

fn js_runtime() -> &'static str {
  let has = |name: &str| {
    std::env::var_os("PATH").is_some_and(|paths| {
      std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
    })
  };
  if has("node") { "node" } else { "bun" }
}

fn is_broadcast_notification(method: &str) -> bool {
  !matches!(
    method,
    "textDocument/didOpen"
      | "textDocument/didChange"
      | "textDocument/didClose"
      | "textDocument/didSave"
      | "textDocument/willSave"
      | "textDocument/willSaveWaitUntil"
  )
}

fn merge_json(target: &mut Value, source: Value) {
  match (target, source) {
    (Value::Object(target), Value::Object(source)) => {
      for (key, value) in source {
        match target.get_mut(&key) {
          Some(target_value) => merge_json(target_value, value),
          None => {
            target.insert(key, value);
          }
        }
      }
    }
    (Value::Array(target), Value::Array(source)) => {
      target.extend(source);
    }
    (target, source) if target.is_null() => *target = source,
    _ => {}
  }
}

async fn read_message<R: AsyncBufRead + Unpin>(
  reader: &mut R,
) -> Result<Option<Value>, AnyError> {
  let mut content_length = None;
  loop {
    let mut line = String::new();
    let read = reader.read_line(&mut line).await?;
    if read == 0 {
      return Ok(None);
    }
    let line = line.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
      break;
    }
    if let Some(value) = line.strip_prefix("Content-Length:") {
      content_length = Some(value.trim().parse::<usize>()?);
    }
  }
  let Some(content_length) = content_length else {
    return Err(anyhow!("LSP message has no Content-Length header"));
  };
  let mut body = vec![0; content_length];
  reader.read_exact(&mut body).await?;
  Ok(Some(ende_core::serde_json::from_slice(&body)?))
}

async fn write_message<W: tokio::io::AsyncWrite + Unpin>(
  writer: &mut W,
  message: &Value,
) -> Result<(), AnyError> {
  let body = ende_core::serde_json::to_vec(message)?;
  writer
    .write_all(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes())
    .await?;
  writer.write_all(&body).await?;
  writer.flush().await?;
  Ok(())
}

/// Finds a Civet language server: `ENDE_CIVET_LSP`, a project-local
/// `node_modules/.bin/civet-lsp`, or `civet-lsp` on `PATH`.
pub fn find_civet_lsp(start: &Path) -> Option<PathBuf> {
  if let Some(configured) = std::env::var_os("ENDE_CIVET_LSP") {
    let configured = PathBuf::from(configured);
    if configured.is_file() {
      return Some(configured);
    }
  }
  let mut dir = Some(start);
  while let Some(current) = dir {
    for name in ["civet-lsp", "civet-lsp.cmd"] {
      let candidate = current.join("node_modules").join(".bin").join(name);
      if candidate.is_file() {
        return Some(candidate);
      }
    }
    dir = current.parent();
  }
  if let Some(paths) = std::env::var_os("PATH") {
    for directory in std::env::split_paths(&paths) {
      for name in ["civet-lsp", "civet-lsp.cmd"] {
        let candidate = directory.join(name);
        if candidate.is_file() {
          return Some(candidate);
        }
      }
    }
  }
  None
}
