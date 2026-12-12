// Copyright 2018-2026 the Deno authors. MIT license.

//! Desktop window management ops for `ende compile --desktop`.
//!
//! These ops are included in the V8 snapshot so their external references
//! are stable. When `DesktopApi` is not present in OpState (non-desktop
//! builds), the ops silently no-op.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use ende_core::FromV8;
use ende_core::OpState;
use ende_core::ToV8;
use ende_core::cppgc::SameObject;
use ende_core::op2;
use ende_core::v8;

/// Thread-safe intermediate value type for crossing the WEF ↔ Ende boundary.
/// Converts directly to V8 values without going through serde.
#[derive(Debug, Clone, PartialEq)]
pub enum DesktopValue {
  Null,
  Bool(bool),
  Int(i32),
  Double(f64),
  String(String),
  List(Vec<DesktopValue>),
  Dict(Vec<(String, DesktopValue)>),
  Binary(Vec<u8>),
}

impl<'a> ToV8<'a> for DesktopValue {
  type Error = std::convert::Infallible;

  fn to_v8(
    self,
    scope: &mut v8::PinScope<'a, '_>,
  ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
    Ok(match self {
      DesktopValue::Null => v8::null(scope).into(),
      DesktopValue::Bool(b) => v8::Boolean::new(scope, b).into(),
      DesktopValue::Int(i) => v8::Integer::new(scope, i).into(),
      DesktopValue::Double(d) => v8::Number::new(scope, d).into(),
      DesktopValue::String(s) => v8::String::new(scope, &s).unwrap().into(),
      DesktopValue::List(l) => {
        let arr = v8::Array::new(scope, l.len() as i32);
        for (i, v) in l.into_iter().enumerate() {
          let val = v.to_v8(scope)?;
          arr.set_index(scope, i as u32, val);
        }
        arr.into()
      }
      DesktopValue::Dict(d) => {
        let obj = v8::Object::new(scope);
        for (k, v) in d {
          let key: v8::Local<v8::Value> =
            v8::String::new(scope, &k).unwrap().into();
          let val = v.to_v8(scope)?;
          obj.set(scope, key, val);
        }
        obj.into()
      }
      DesktopValue::Binary(b) => {
        let len = b.len();
        let store = v8::ArrayBuffer::new_backing_store_from_vec(b);
        let ab = v8::ArrayBuffer::with_backing_store(scope, &store.into());
        v8::Uint8Array::new(scope, ab, 0, len).unwrap().into()
      }
    })
  }
}

// Serde support so `DesktopValue` can ride inside `#[serde]` op payloads
// (`DesktopEvent::BindCall` args, `op_desktop_resolve_bind_call` results).
// Unlike `serde_json::Value`, `Binary` maps to serde bytes, which serde_v8
// materializes as a `Uint8Array` — this is what lets binding arguments and
// return values carry binary data (see denoland/deno#36498).
//
// The view type is not preserved. serde_v8 routes every `ArrayBufferView`
// and `ArrayBuffer` to `visit_byte_buf`, so a `Float64Array`, `Int32Array`,
// `DataView` or bare `ArrayBuffer` arrives on the other side as raw bytes
// (a `Uint8Array` going out, an `ArrayBuffer` in the renderer's own glue).
// Callers that need the original view must carry the type themselves. This
// is lossy, but only relative to a transport that never worked: before
// #36498 any of these was a hard `invalid type: byte array` error.
impl serde::Serialize for DesktopValue {
  fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
  where
    S: serde::Serializer,
  {
    use serde::ser::SerializeMap;
    use serde::ser::SerializeSeq;
    match self {
      DesktopValue::Null => serializer.serialize_unit(),
      DesktopValue::Bool(b) => serializer.serialize_bool(*b),
      DesktopValue::Int(i) => serializer.serialize_i32(*i),
      DesktopValue::Double(d) => serializer.serialize_f64(*d),
      DesktopValue::String(s) => serializer.serialize_str(s),
      DesktopValue::List(l) => {
        let mut seq = serializer.serialize_seq(Some(l.len()))?;
        for v in l {
          seq.serialize_element(v)?;
        }
        seq.end()
      }
      DesktopValue::Dict(d) => {
        let mut map = serializer.serialize_map(Some(d.len()))?;
        for (k, v) in d {
          map.serialize_entry(k, v)?;
        }
        map.end()
      }
      DesktopValue::Binary(b) => serializer.serialize_bytes(b),
    }
  }
}

impl<'de> serde::Deserialize<'de> for DesktopValue {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    struct ValueVisitor {
      depth: usize,
    }

    /// Threads the current nesting depth through nested values, which a
    /// bare `Deserialize` impl has nowhere to carry.
    struct ValueSeed {
      depth: usize,
    }

    impl<'de> serde::de::DeserializeSeed<'de> for ValueSeed {
      type Value = DesktopValue;

      fn deserialize<D>(self, deserializer: D) -> Result<DesktopValue, D::Error>
      where
        D: serde::Deserializer<'de>,
      {
        deserializer.deserialize_any(ValueVisitor { depth: self.depth })
      }
    }

    impl<'de> serde::de::Visitor<'de> for ValueVisitor {
      type Value = DesktopValue;

      fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON-compatible value or binary data")
      }

      fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(DesktopValue::Bool(v))
      }

      fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(match i32::try_from(v) {
          Ok(i) => DesktopValue::Int(i),
          Err(_) => DesktopValue::Double(v as f64),
        })
      }

      fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(match i32::try_from(v) {
          Ok(i) => DesktopValue::Int(i),
          Err(_) => DesktopValue::Double(v as f64),
        })
      }

      fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        Ok(DesktopValue::Double(v))
      }

      fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(DesktopValue::String(v.to_owned()))
      }

      fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(DesktopValue::String(v))
      }

      fn visit_bytes<E>(self, v: &[u8]) -> Result<Self::Value, E> {
        Ok(DesktopValue::Binary(v.to_vec()))
      }

      fn visit_byte_buf<E>(self, v: Vec<u8>) -> Result<Self::Value, E> {
        Ok(DesktopValue::Binary(v))
      }

      fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(DesktopValue::Null)
      }

      fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(DesktopValue::Null)
      }

      fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
      where
        D: serde::Deserializer<'de>,
      {
        use serde::de::DeserializeSeed;
        ValueSeed { depth: self.depth }.deserialize(deserializer)
      }

      fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
      where
        A: serde::de::SeqAccess<'de>,
      {
        let depth = self.depth.checked_add(1).filter(|d| *d <= MAX_DEPTH);
        let Some(depth) = depth else {
          return Err(nesting_too_deep());
        };
        let mut list = Vec::new();
        while let Some(v) = seq.next_element_seed(ValueSeed { depth })? {
          list.push(v);
        }
        Ok(DesktopValue::List(list))
      }

      fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
      where
        A: serde::de::MapAccess<'de>,
      {
        let depth = self.depth.checked_add(1).filter(|d| *d <= MAX_DEPTH);
        let Some(depth) = depth else {
          return Err(nesting_too_deep());
        };
        let mut dict = Vec::new();
        while let Some(k) = map.next_key::<String>()? {
          dict.push((k, map.next_value_seed(ValueSeed { depth })?));
        }
        Ok(DesktopValue::Dict(dict))
      }
    }

    deserializer.deserialize_any(ValueVisitor { depth: 0 })
  }
}

/// Nesting depth accepted anywhere a `DesktopValue` is built from data the
/// runtime didn't produce itself.
///
/// Every conversion in and out of `DesktopValue` recurses once per level, so
/// without a bound a deeply nested value walks the runtime thread off the end
/// of its stack instead of surfacing an error to the caller. Matches
/// `serde_json`'s own recursion limit.
///
/// Two paths have to honour it, in opposite directions:
///
/// - JS → Rust, enforced by the `Deserialize` impl below. A self-referential
///   value returned from a binding handler (`const o = {}; o.self = o; return
///   o`) is the realistic source.
/// - renderer → Rust, enforced by `laufey_value_to_desktop_value` in
///   `cli/rt_desktop`, which converts renderer-supplied binding *arguments*
///   before the deserializer is ever involved. A `laufey::Value` can't be
///   cyclic — something upstream would have had to resolve the cycle to build
///   it — but its depth is still whatever the renderer sent.
///
/// Bounding both entry points is what makes `DesktopValue::to_v8` safe: it
/// recurses too, and only ever walks a value that arrived through one of them.
pub const MAX_DEPTH: usize = 128;

fn nesting_too_deep<E: serde::de::Error>() -> E {
  serde::de::Error::custom(format!(
    "binding value nested deeper than {MAX_DEPTH} levels (cyclic?)"
  ))
}

/// Wraps a `Result<DesktopValue, DesktopValue>` from `execute_js`.
/// Converts to `{ ok: true, value }` or `{ ok: false, value }`.
pub struct ExecuteJsResult(pub Result<DesktopValue, DesktopValue>);

impl<'a> ToV8<'a> for ExecuteJsResult {
  type Error = std::convert::Infallible;

  fn to_v8(
    self,
    scope: &mut v8::PinScope<'a, '_>,
  ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
    let obj = v8::Object::new(scope);

    let ok_key: v8::Local<v8::Value> =
      v8::String::new(scope, "ok").unwrap().into();
    let value_key: v8::Local<v8::Value> =
      v8::String::new(scope, "value").unwrap().into();

    let (ok, val) = match self.0 {
      Ok(v) => (true, v.to_v8(scope)?),
      Err(v) => (false, v.to_v8(scope)?),
    };

    obj.set(scope, ok_key, v8::Boolean::new(scope, ok).into());
    obj.set(scope, value_key, val);
    Ok(obj.into())
  }
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenDevtoolsOptions {
  pub renderer: Option<bool>,
  pub ende: Option<bool>,
  /// Deprecated alias of `ende`.
  pub deno: Option<bool>,
}

impl OpenDevtoolsOptions {
  /// Which isolates to inspect: `(renderer, ende)`. `ende` wins over the
  /// deprecated `deno`.
  fn targets(&self) -> (bool, bool) {
    (
      self.renderer.unwrap_or(true),
      self.ende.or(self.deno).unwrap_or(true),
    )
  }
}

/// Warns about the deprecated `deno` option of `openDevtools()`, once per
/// process. Returns whether the warning was printed.
fn warn_deprecated_devtools_deno_option() -> bool {
  static WARNED: AtomicBool = AtomicBool::new(false);
  if WARNED.swap(true, Ordering::Relaxed) {
    return false;
  }
  log::warn!(
    "Warning: The openDevtools() option \"deno\" is deprecated. Use \"ende\" instead."
  );
  true
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintToPdfOptions {
  pub path: Option<String>,
}

/// A single event type that flows from the laufey backend to the Ende runtime.
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DesktopEvent {
  #[serde(rename_all = "camelCase")]
  AppMenuClick { window_id: u32, id: String },
  #[serde(rename_all = "camelCase")]
  ContextMenuClick { window_id: u32, id: String },
  #[serde(rename_all = "camelCase")]
  KeyboardEvent {
    window_id: u32,
    r#type: String,
    key: String,
    code: String,
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
    repeat: bool,
  },
  #[serde(rename_all = "camelCase")]
  BindCall {
    window_id: u32,
    name: String,
    args: Vec<DesktopValue>,
    call_id: u32,
  },
  #[serde(rename_all = "camelCase")]
  MouseClick {
    window_id: u32,
    state: String,
    button: i32,
    client_x: f64,
    client_y: f64,
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
    click_count: i32,
  },
  #[serde(rename_all = "camelCase")]
  MouseMove {
    window_id: u32,
    client_x: f64,
    client_y: f64,
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
  },
  #[serde(rename_all = "camelCase")]
  Wheel {
    window_id: u32,
    delta_x: f64,
    delta_y: f64,
    delta_mode: i32,
    client_x: f64,
    client_y: f64,
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
  },
  #[serde(rename_all = "camelCase")]
  CursorEnterLeave {
    window_id: u32,
    entered: bool,
    client_x: f64,
    client_y: f64,
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
  },
  #[serde(rename_all = "camelCase")]
  FocusChanged { window_id: u32, focused: bool },
  #[serde(rename_all = "camelCase")]
  WindowResize {
    window_id: u32,
    width: i32,
    height: i32,
  },
  #[serde(rename_all = "camelCase")]
  WindowMove { window_id: u32, x: i32, y: i32 },
  #[serde(rename_all = "camelCase")]
  PageLoad { window_id: u32 },
  #[serde(rename_all = "camelCase")]
  CloseRequested { window_id: u32 },
  #[serde(rename_all = "camelCase")]
  RuntimeError {
    message: String,
    stack: Option<String>,
  },
  #[serde(rename_all = "camelCase")]
  DockMenuClick { id: String },
  #[serde(rename_all = "camelCase")]
  DockReopen { has_visible_windows: bool },
  /// A deep link (`<scheme>://...`) was opened and routed to this app, either
  /// at launch (cold start) or while already running. Carries the full URL.
  #[serde(rename_all = "camelCase")]
  OpenUrl { url: String },
  #[serde(rename_all = "camelCase")]
  TrayClick { tray_id: u32 },
  #[serde(rename_all = "camelCase")]
  TrayDoubleClick { tray_id: u32 },
  #[serde(rename_all = "camelCase")]
  TrayMenuClick { tray_id: u32, id: String },
  #[serde(rename_all = "camelCase")]
  NotificationShow { notification_id: u32 },
  #[serde(rename_all = "camelCase")]
  NotificationClick { notification_id: u32 },
  #[serde(rename_all = "camelCase")]
  NotificationClose { notification_id: u32 },
  #[serde(rename_all = "camelCase")]
  NotificationError { notification_id: u32 },
}

impl DesktopEvent {
  /// Continuous events report the latest state of something that changes
  /// many times a second: the pointer, the wheel, the window's size and
  /// position. A runtime that falls behind loses little by skipping some of
  /// them. Every other event is discrete: dropping a close request, a page
  /// load, a focus change, a key or a menu click leaves the app in the wrong
  /// state.
  fn is_continuous(&self) -> bool {
    matches!(
      self,
      Self::MouseMove { .. }
        | Self::Wheel { .. }
        | Self::WindowResize { .. }
        | Self::WindowMove { .. }
    )
  }
}

/// How many continuous events may wait for the runtime at once. A
/// misbehaving renderer could otherwise flood mouse-move or wheel events fast
/// enough to OOM the runtime. Discrete events don't count toward the limit and
/// are never dropped.
const DESKTOP_CONTINUOUS_EVENT_LIMIT: usize = 1024;

/// Sends events from the backend's threads to the runtime. Never blocks: the
/// backend calls it from its UI thread.
#[derive(Clone)]
pub struct DesktopEventSender {
  tx: tokio::sync::mpsc::UnboundedSender<DesktopEvent>,
  queued_continuous: Arc<AtomicUsize>,
}

impl DesktopEventSender {
  /// Queue an event for the runtime. A discrete event is always queued. A
  /// continuous event is dropped while [`DESKTOP_CONTINUOUS_EVENT_LIMIT`] of
  /// them are already waiting. Returns `false` if the event wasn't queued:
  /// it was dropped that way, or the runtime has stopped receiving.
  pub fn send(&self, event: DesktopEvent) -> bool {
    let continuous = event.is_continuous();
    if continuous
      && self.queued_continuous.fetch_add(1, Ordering::Relaxed)
        >= DESKTOP_CONTINUOUS_EVENT_LIMIT
    {
      self.queued_continuous.fetch_sub(1, Ordering::Relaxed);
      log::debug!(
        "desktop event queue full; dropping a continuous event (the renderer is producing events faster than the runtime drains them)"
      );
      return false;
    }
    if self.tx.send(event).is_err() {
      if continuous {
        self.queued_continuous.fetch_sub(1, Ordering::Relaxed);
      }
      return false;
    }
    true
  }
}

/// The runtime's end of the desktop event channel.
#[derive(Clone)]
pub struct DesktopEventReceiver {
  rx:
    Arc<tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<DesktopEvent>>>,
  queued_continuous: Arc<AtomicUsize>,
}

impl DesktopEventReceiver {
  /// The next event, or `None` once every sender is gone.
  pub async fn recv(&self) -> Option<DesktopEvent> {
    let event = self.rx.lock().await.recv().await?;
    if event.is_continuous() {
      self.queued_continuous.fetch_sub(1, Ordering::Relaxed);
    }
    Some(event)
  }
}

pub fn create_desktop_event_channel()
-> (DesktopEventSender, DesktopEventReceiver) {
  let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
  let queued_continuous = Arc::new(AtomicUsize::new(0));
  (
    DesktopEventSender {
      tx,
      queued_continuous: queued_continuous.clone(),
    },
    DesktopEventReceiver {
      rx: Arc::new(tokio::sync::Mutex::new(rx)),
      queued_continuous,
    },
  )
}

/// A pending call from the webview to a bound Ende function.
pub struct PendingBindCall {
  pub name: String,
  pub args: Vec<DesktopValue>,
  pub response: tokio::sync::oneshot::Sender<Result<DesktopValue, String>>,
}

type PendingBindResponsesMap =
  HashMap<u32, tokio::sync::oneshot::Sender<Result<DesktopValue, String>>>;

#[derive(Clone)]
pub struct PendingBindResponses(
  pub Arc<std::sync::Mutex<PendingBindResponsesMap>>,
);

impl PendingBindResponses {
  pub fn new() -> Self {
    Self::default()
  }
}

impl Default for PendingBindResponses {
  fn default() -> Self {
    Self(Arc::new(std::sync::Mutex::new(HashMap::new())))
  }
}

static BIND_CALL_COUNTER: AtomicU32 = AtomicU32::new(1);

/// Assign a call_id for a bind call and register its response sender.
/// Returns the call_id to embed in the `DesktopEvent::BindCall`.
pub fn register_bind_call(
  responses: &PendingBindResponses,
  response: tokio::sync::oneshot::Sender<Result<DesktopValue, String>>,
) -> u32 {
  let call_id = BIND_CALL_COUNTER.fetch_add(1, Ordering::Relaxed);
  responses.0.lock().unwrap().insert(call_id, response);
  call_id
}

/// Trait for desktop window operations. Implemented by the desktop
/// runtime (endert_desktop) to bridge to the laufey backend.
///
/// All per-window methods take a `window_id` identifying the target window.
pub trait DesktopApi: Send + Sync + 'static {
  /// Create a new window with the given dimensions and return its ID.
  ///
  /// `frameless` drops the title bar and standard window chrome.
  /// `no_activate` makes the window a floating, non-activating utility panel
  /// (used for tray / menu-bar popovers): it floats above normal windows and
  /// does not steal key focus from the foreground app when shown.
  /// `transparent` gives the window a transparent background so the page's own
  /// alpha composites against whatever is behind the window. These are all
  /// creation-time properties and cannot be changed afterwards.
  /// `hidden` creates the window without showing it, so an app can drive a
  /// window off-screen (e.g. a headless print-to-PDF flow) and reveal it
  /// later with `show`, or never at all.
  #[allow(clippy::too_many_arguments, reason = "construction")]
  fn create_window(
    &self,
    width: i32,
    height: i32,
    frameless: bool,
    no_activate: bool,
    transparent_titlebar: bool,
    transparent: bool,
    hidden: bool,
  ) -> u32;
  /// Close a specific window. Also answers a pending native close request
  /// for it (see `answer_close_request`).
  fn close_window(&self, window_id: u32);
  /// JS has answered a native close request (the close button, Cmd+W) for
  /// this window without closing it: a `close` listener called
  /// `preventDefault()`, or the window was hidden instead. Stops the answer
  /// timeout that would otherwise close the window anyway.
  fn answer_close_request(&self, window_id: u32);
  /// A WebGPU surface now holds this window's native handles. A close
  /// request that times out hides the window instead of destroying it.
  fn set_surface_attached(&self, window_id: u32);
  /// Returns true if the given window has been closed (either via
  /// `close_window` or because the OS window was destroyed).
  fn is_closed(&self, window_id: u32) -> bool;

  fn set_title(&self, window_id: u32, title: &str);

  fn get_window_size(&self, window_id: u32) -> (i32, i32);
  fn set_window_size(&self, window_id: u32, width: i32, height: i32);

  fn get_window_position(&self, window_id: u32) -> (i32, i32);
  fn set_window_position(&self, window_id: u32, x: i32, y: i32);

  fn is_resizable(&self, window_id: u32) -> bool;
  fn set_resizable(&self, window_id: u32, resizable: bool);

  fn is_always_on_top(&self, window_id: u32) -> bool;
  fn set_always_on_top(&self, window_id: u32, always_on_top: bool);

  /// Overall window opacity in `0.0..=1.0` (1.0 == fully opaque). Fades the
  /// whole window uniformly (chrome included), unlike the `transparent`
  /// creation flag which honors the page's per-pixel alpha.
  fn get_window_opacity(&self, window_id: u32) -> f64;
  fn set_window_opacity(&self, window_id: u32, opacity: f64);

  fn is_visible(&self, window_id: u32) -> bool;
  fn show(&self, window_id: u32);
  fn hide(&self, window_id: u32);
  fn focus(&self, window_id: u32);

  fn bind(&self, window_id: u32, name: &str);
  fn unbind(&self, window_id: u32, name: &str);

  fn navigate(&self, window_id: u32, url: &str);
  fn quit(&self);
  fn set_application_menu(&self, window_id: u32, menu: Vec<MenuItem>);
  fn show_context_menu(
    &self,
    window_id: u32,
    x: i32,
    y: i32,
    menu: Vec<MenuItem>,
  );

  /// Best-effort fetch of the OS-level window/display handles for the
  /// given window. Returning `Err` instead of panicking matters because
  /// this trait method is reachable from a v8 op handler but its
  /// implementation is invoked across the laufey C ABI; an unwind through
  /// that boundary would be UB.
  fn get_raw_window_handle(
    &self,
    window_id: u32,
  ) -> Result<
    (
      raw_window_handle::RawWindowHandle,
      raw_window_handle::RawDisplayHandle,
    ),
    deno_error::JsErrorBox,
  >;

  /// Run `f` on the backend's UI thread and block until it returns.
  ///
  /// For ops that touch native state only the UI thread may use, from the
  /// runtime thread: on macOS, AppKit's `NSView` (wgpu creating a Metal
  /// surface). `f` runs inline where no hop is needed.
  fn run_on_ui_thread(&self, f: Box<dyn FnOnce() + Send>);

  fn open_devtools(&self, window_id: u32, renderer: bool, ende: bool);

  fn execute_js(
    &self,
    window_id: u32,
    script: &str,
    callback: Box<
      dyn FnOnce(Result<DesktopValue, DesktopValue>) + Send + 'static,
    >,
  );

  /// Render the window's current page to a PDF and pass the bytes to
  /// `callback`. Errors, including "unsupported by this backend", go through
  /// its `Err`. The backend never writes a file: `BrowserWindow.printToPdf()`
  /// writes its `path` itself, after a write permission check. The callback
  /// runs exactly once, on any thread (normally the UI thread), so it must
  /// only hand the result off.
  fn print_to_pdf(
    &self,
    window_id: u32,
    callback: Box<dyn FnOnce(Result<Vec<u8>, String>) + Send + 'static>,
  );
  /// Whether the backend can render a page to PDF. The raw backend has no
  /// web page, so it can't.
  fn supports_print_to_pdf(&self) -> bool;

  fn alert(&self, title: &str, message: &str);
  /// Show a modal confirm dialog. Blocks the calling thread until the
  /// user dismisses it; the platform's modal run loop pumps OS events
  /// while the dialog is up so other windows continue to render and
  /// respond.
  fn confirm(&self, title: &str, message: &str) -> bool;
  /// Show a modal prompt dialog. Returns the entered text on confirm,
  /// `None` on cancel. Blocking semantics as `confirm`.
  fn prompt(
    &self,
    title: &str,
    message: &str,
    default_value: &str,
  ) -> Option<String>;

  /// Read the system clipboard's plain-text content. Returns `None` if the
  /// clipboard is empty, holds no text, or the backend has no clipboard
  /// support.
  fn read_clipboard_text(&self) -> Option<String>;
  /// Replace the system clipboard's content with `text`. An empty string
  /// clears the clipboard.
  fn write_clipboard_text(&self, text: &str);

  /// Set a short text badge on the app's dock / taskbar icon. An empty
  /// string clears the badge.
  fn set_dock_badge(&self, text: &str);
  /// Bounce the dock icon (macOS) or the closest native analog. `critical`
  /// maps to a continuous bounce; otherwise a single bounce.
  fn bounce_dock(&self, critical: bool);
  /// Set a custom right-click menu on the app's dock icon (macOS only).
  /// `None` clears any menu previously set.
  fn set_dock_menu(&self, menu: Option<Vec<MenuItem>>);
  /// Show or hide the app's dock icon (macOS activation policy).
  fn set_dock_visible(&self, visible: bool);

  /// Returns `0` if the backend doesn't support tray icons.
  fn create_tray(&self) -> u32;
  /// Destroy a tray icon previously created with `create_tray`.
  fn destroy_tray(&self, tray_id: u32);
  /// Set the tray icon image from PNG-encoded bytes.
  fn set_tray_icon(&self, tray_id: u32, png_bytes: &[u8]);
  /// Set the tray icon used in OS dark mode. `None` clears it.
  fn set_tray_icon_dark(&self, tray_id: u32, png_bytes: Option<&[u8]>);
  /// Set the tooltip shown on hover. `None` clears it.
  fn set_tray_tooltip(&self, tray_id: u32, text: Option<&str>);
  /// Set the right-click context menu on the tray icon. `None` clears
  /// any menu previously set.
  fn set_tray_menu(&self, tray_id: u32, menu: Option<Vec<MenuItem>>);
  /// The tray icon's screen rectangle `(x, y, width, height)` in the same
  /// top-left-origin coordinate space as window positions, or `None` if the
  /// icon has no on-screen position yet or the backend can't report it. Used
  /// to anchor a popover window under the icon.
  fn get_tray_bounds(&self, tray_id: u32) -> Option<(i32, i32, i32, i32)>;

  /// Show an OS notification. Returns the notification id (`0` if the
  /// backend doesn't support system notifications). Events for this
  /// notification (`Show`, `Click`, `Close`, `Error`) are delivered via
  /// the desktop event channel keyed by the returned id.
  fn show_notification(
    &self,
    title: &str,
    body: Option<&str>,
    icon: Option<&[u8]>,
    tag: Option<&str>,
    silent: Option<bool>,
    require_interaction: Option<bool>,
  ) -> u32;
  /// Dismiss a notification previously shown via `show_notification`.
  /// No-op if the id is unknown or already dismissed.
  fn close_notification(&self, notification_id: u32);

  /// Whether notifications can work at all on this backend. When they can't,
  /// `Notification.permission` starts out "denied".
  fn notifications_supported(&self) -> bool {
    true
  }

  /// Request OS authorization to show notifications. If the user has not
  /// yet decided, this triggers a system prompt; otherwise the cached
  /// decision is returned without a re-prompt. The callback fires on the
  /// UI thread with one of [`PermissionState::Granted`],
  /// [`PermissionState::Denied`], [`PermissionState::Prompt`] (rare —
  /// happens if the user dismissed the prompt without deciding) or
  /// [`PermissionState::Unsupported`] (backend / platform has no
  /// permission model — e.g. an unbundled macOS process, Linux libnotify).
  fn request_notification_permission(
    &self,
    cb: Box<dyn FnOnce(PermissionState) + Send + 'static>,
  );
  /// Query the current authorization state without prompting. Same status
  /// codes as [`request_notification_permission`].
  fn query_notification_permission(
    &self,
    cb: Box<dyn FnOnce(PermissionState) + Send + 'static>,
  );
}

/// Authorization state for a capability that the OS (or a runtime
/// component) gates. Mirrors the Web Permissions API state set with an
/// extra `Unsupported` variant for environments where the capability has
/// no permission model at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionState {
  Granted,
  Denied,
  Prompt,
  Unsupported,
}

/// Stores the window ID of the initial window created during runtime init.
/// The first `BrowserWindow` constructor takes this ID to wrap the existing
/// window; subsequent constructors create new windows.
pub struct InitialWindowId(pub std::sync::Mutex<Option<u32>>);

/// The initial window's size from ende.json `desktop.initialWindow`. The
/// first `BrowserWindow` keeps the dimension its options don't set.
pub struct InitialWindowSize {
  pub width: i32,
  pub height: i32,
}

/// The compiled app's name (from ende.json `desktop.app.name`, falling back to
/// the output file name). Used as the default window title so a window the app
/// doesn't explicitly title shows the app name instead of the backend's
/// internal default (`laufey_webview`).
pub struct DesktopAppName(pub String);

struct BrowserWindow {
  api: Arc<dyn DesktopApi>,
  window_id: u32,
  surface: SameObject<ende_canvas::byow::UnsafeWindowSurface>,
  /// Set when JS has taken a `getNativeWindow()` surface. Once a webgpu
  /// surface holds the underlying raw window handles, destroying the OS
  /// window underneath it would dangle those handles in wgpu-internal state
  /// (use-after-free at present). We refuse to destroy the window in that
  /// case and only hide it; the surface keeps the window alive until JS
  /// releases the BrowserWindow (cppgc) and with it the surface.
  surface_taken: std::cell::Cell<bool>,
}

/// Create a wgpu surface for a window on the backend's UI thread.
///
/// On macOS, wgpu's Metal surface (`raw-window-metal`) reads the window's
/// `NSView`, which AppKit allows only on the main thread, and ops run on the
/// runtime thread: creating the surface there panicked (denoland/deno#36738).
/// Only creation hops. `present()` stays on the runtime thread once the
/// `CAMetalLayer` exists.
///
/// # Safety
///
/// The handles must stay valid for the lifetime of the surface.
unsafe fn create_surface_on_ui_thread(
  api: &dyn DesktopApi,
  instance: &ende_webgpu::Instance,
  window_handle: raw_window_handle::RawWindowHandle,
  display_handle: raw_window_handle::RawDisplayHandle,
) -> Result<ende_webgpu::wgpu_core::id::SurfaceId, String> {
  struct CreateSurface {
    instance: ende_webgpu::Instance,
    window_handle: raw_window_handle::RawWindowHandle,
    display_handle: raw_window_handle::RawDisplayHandle,
  }
  // SAFETY: the raw handles are `!Send` only because they point at UI-thread
  // objects. They move to the UI thread, which is where wgpu dereferences
  // them.
  unsafe impl Send for CreateSurface {}
  impl CreateSurface {
    fn run(self) -> Result<ende_webgpu::wgpu_core::id::SurfaceId, String> {
      // SAFETY: the caller of `create_surface_on_ui_thread` keeps the handles
      // valid for the surface's lifetime.
      unsafe {
        self.instance.instance_create_surface(
          Some(self.display_handle),
          self.window_handle,
          None,
        )
      }
      .map_err(|e| e.to_string())
    }
  }

  let task = CreateSurface {
    instance: instance.clone(),
    window_handle,
    display_handle,
  };
  let (tx, rx) = std::sync::mpsc::sync_channel(1);
  api.run_on_ui_thread(Box::new(move || {
    let _ = tx.send(task.run());
  }));
  rx.recv()
    .map_err(|_| "the UI thread task did not complete".to_string())?
}

/// The desktop backend, or a clear error where there is none. Only the main
/// thread of an `ende desktop` app has one: a Worker (or `ende run`) can
/// reach the desktop classes through the internal ops, and used to panic.
fn desktop_api(
  state: &OpState,
  class: &str,
) -> Result<Arc<dyn DesktopApi>, deno_error::JsErrorBox> {
  state.try_borrow::<Arc<dyn DesktopApi>>().cloned().ok_or_else(|| {
    deno_error::JsErrorBox::new(
      "NotSupported",
      format!(
        "{class} is only available on the main thread of an `ende desktop` app"
      ),
    )
  })
}

// SAFETY: we're sure this can be GCed
unsafe impl ende_core::GarbageCollected for BrowserWindow {
  fn trace(&self, _visitor: &mut ende_core::v8::cppgc::Visitor) {}

  fn get_name(&self) -> &'static std::ffi::CStr {
    c"BrowserWindow"
  }
}

impl ende_core::Resource for BrowserWindow {
  fn name(&self) -> Cow<'_, str> {
    "BrowserWindow".into()
  }
}

struct EventTargetSetup {
  brand: v8::Global<v8::Value>,
  set_event_target_data: v8::Global<v8::Function>,
}

#[op2]
impl BrowserWindow {
  #[constructor]
  fn new(
    state: &OpState,
    scope: &mut v8::PinScope<'_, '_>,
    #[scoped] options: Option<BrowserWindowOptions>,
  ) -> Result<v8::Global<v8::Value>, deno_error::JsErrorBox> {
    let api = desktop_api(state, "BrowserWindow")?;

    let visible = options.as_ref().and_then(|o| o.visible).unwrap_or(true);

    // Use the initial window if this is the first BrowserWindow,
    // otherwise create a new one.
    let (window_id, adopted) = match state
      .try_borrow::<InitialWindowId>()
      .and_then(|iw| iw.0.lock().unwrap().take())
    {
      // First BrowserWindow: reuse the pre-created initial window. That window
      // is created hidden from `desktop.initialWindow` and auto-revealed once
      // its first navigation paints (unless `showOnFirstLoad` is false), so
      // its creation-time options can't change here. Honor
      // `{ visible: false }` by hiding it now, which also flags it so the
      // deferred reveal does not override the app's intent.
      Some(id) => {
        if !visible {
          api.hide(id);
        }
        (id, true)
      }
      None => {
        let width = options.as_ref().and_then(|o| o.width).unwrap_or(800);
        let height = options.as_ref().and_then(|o| o.height).unwrap_or(600);
        let frameless =
          options.as_ref().and_then(|o| o.frameless).unwrap_or(false);
        let no_activate = options
          .as_ref()
          .and_then(|o| o.no_activate)
          .unwrap_or(false);
        let transparent_titlebar = options
          .as_ref()
          .and_then(|o| o.transparent_titlebar)
          .unwrap_or(false);
        let transparent = options
          .as_ref()
          .and_then(|o| o.transparent)
          .unwrap_or(false);
        let id = api.create_window(
          width,
          height,
          frameless,
          no_activate,
          transparent_titlebar,
          transparent,
          !visible,
        );
        (id, false)
      }
    };

    // Default the window title to the app name when the app doesn't set one,
    // so the window shows e.g. "MyApp" instead of the backend's internal
    // default (`laufey_webview`). An explicit `title` option below overrides
    // this, and a page that sets `document.title` overrides it at the OS level.
    if options.as_ref().and_then(|o| o.title.as_ref()).is_none()
      && let Some(name) = state.try_borrow::<DesktopAppName>()
      && !name.0.is_empty()
    {
      api.set_title(window_id, &name.0);
    }

    if let Some(options) = &options {
      if let Some(title) = &options.title {
        api.set_title(window_id, title);
      }
      if !adopted {
        api.set_window_size(
          window_id,
          options.width.unwrap_or(800),
          options.height.unwrap_or(600),
        );
      } else if options.width.is_some() || options.height.is_some() {
        // The initial window already has the size from
        // `desktop.initialWindow`: keep the dimension the app didn't pass.
        // (Not `get_window_size`: the raw backend reports physical pixels.)
        let (width, height) = state
          .try_borrow::<InitialWindowSize>()
          .map_or((800, 600), |size| (size.width, size.height));
        api.set_window_size(
          window_id,
          options.width.unwrap_or(width),
          options.height.unwrap_or(height),
        );
      }
      if let (Some(x), Some(y)) = (options.x, options.y) {
        api.set_window_position(window_id, x, y);
      }
      if let Some(resizable) = options.resizable {
        api.set_resizable(window_id, resizable);
      }
      if let Some(always_on_top) = options.always_on_top {
        api.set_always_on_top(window_id, always_on_top);
      }
      if let Some(opacity) = options.opacity {
        api.set_window_opacity(window_id, opacity);
      }
    }

    let window = BrowserWindow {
      api,
      window_id,
      surface: SameObject::new(),
      surface_taken: std::cell::Cell::new(false),
    };
    let window = ende_core::cppgc::make_cppgc_object(scope, window);
    let event_target_setup = state.borrow::<EventTargetSetup>();
    let webidl_brand = v8::Local::new(scope, event_target_setup.brand.clone());
    window.set(scope, webidl_brand, webidl_brand);
    let set_event_target_data =
      v8::Local::new(scope, event_target_setup.set_event_target_data.clone());
    let null = v8::null(scope);
    set_event_target_data.call(scope, null.into(), &[window.into()]);
    let window = window.cast::<v8::Value>();

    Ok(v8::Global::new(scope, window))
  }

  #[getter]
  fn window_id(&self) -> u32 {
    self.window_id
  }

  // Keep the native primitive separate from DESKTOP_JS's public `bind`
  // wrapper. The deferred fast-call upgrade may replace this symbol-backed
  // method without overwriting the wrapper.
  #[fast]
  #[symbol("Deno_privateDesktopBind")]
  fn bind(&self, #[string] name: &str) {
    self.api.bind(self.window_id, name);
  }

  #[fast]
  #[symbol("Deno_privateDesktopUnbind")]
  fn unbind(&self, #[string] name: &str) {
    self.api.unbind(self.window_id, name);
  }

  #[fast]
  fn set_title(&self, #[string] title: &str) {
    self.api.set_title(self.window_id, title);
  }

  fn get_size(&self) -> (i32, i32) {
    self.api.get_window_size(self.window_id)
  }

  #[fast]
  fn set_size(&self, #[smi] width: i32, #[smi] height: i32) {
    self.api.set_window_size(self.window_id, width, height);
  }

  fn get_position(&self) -> (i32, i32) {
    self.api.get_window_position(self.window_id)
  }

  #[fast]
  fn set_position(&self, #[smi] x: i32, #[smi] y: i32) {
    self.api.set_window_position(self.window_id, x, y);
  }

  #[fast]
  fn is_resizable(&self) -> bool {
    self.api.is_resizable(self.window_id)
  }

  #[fast]
  fn set_resizable(&self, resizable: bool) {
    self.api.set_resizable(self.window_id, resizable);
  }

  #[fast]
  fn is_always_on_top(&self) -> bool {
    self.api.is_always_on_top(self.window_id)
  }

  #[fast]
  fn set_always_on_top(&self, always_on_top: bool) {
    self.api.set_always_on_top(self.window_id, always_on_top);
  }

  #[fast]
  fn get_opacity(&self) -> f64 {
    self.api.get_window_opacity(self.window_id)
  }

  #[fast]
  fn set_opacity(&self, opacity: f64) {
    self.api.set_window_opacity(self.window_id, opacity);
  }

  #[fast]
  fn is_closed(&self) -> bool {
    self.api.is_closed(self.window_id)
  }

  #[fast]
  fn close(&self) {
    if self.surface_taken.get() {
      // A WebGPU surface is referencing this window's native handles.
      // Destroying the OS window now would dangle those handles. Hide
      // instead; cleanup happens when the BrowserWindow is GC'd.
      log::warn!(
        "BrowserWindow.close(): a WebGPU surface is still attached; hiding window instead of destroying it"
      );
      self.api.hide(self.window_id);
      self.api.answer_close_request(self.window_id);
      return;
    }
    self.api.close_window(self.window_id);
  }

  #[fast]
  fn is_visible(&self) -> bool {
    self.api.is_visible(self.window_id)
  }

  #[fast]
  fn show(&self) {
    self.api.show(self.window_id);
  }

  #[fast]
  fn hide(&self) {
    self.api.hide(self.window_id);
  }

  #[fast]
  fn focus(&self) {
    self.api.focus(self.window_id);
  }

  #[fast]
  fn navigate(&self, #[string] url: &str) {
    self.api.navigate(self.window_id, url);
  }

  fn open_devtools(
    &self,
    #[serde] options: Option<OpenDevtoolsOptions>,
  ) -> Result<(), deno_error::JsErrorBox> {
    let options = options.unwrap_or_default();
    if options.deno.is_some() {
      warn_deprecated_devtools_deno_option();
    }
    let (renderer, ende) = options.targets();
    if !renderer && !ende {
      return Err(deno_error::JsErrorBox::type_error(
        "At least one of 'renderer' or 'ende' must be true",
      ));
    }
    self.api.open_devtools(self.window_id, renderer, ende);
    Ok(())
  }

  #[fast]
  fn reload(&self) {
    self
      .api
      .execute_js(self.window_id, "location.reload()", Box::new(|_| {}));
  }

  async fn execute_js(
    &self,
    #[string] script: String,
  ) -> Result<ExecuteJsResult, deno_error::JsErrorBox> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    self.api.execute_js(
      self.window_id,
      &script,
      Box::new(move |result| {
        let _ = tx.send(result);
      }),
    );
    let result = rx.await.map_err(|_| {
      deno_error::JsErrorBox::generic("execute_js callback dropped")
    })?;
    Ok(ExecuteJsResult(result))
  }

  async fn print_to_pdf(
    &self,
    state: Rc<RefCell<OpState>>,
    #[serde] options: Option<PrintToPdfOptions>,
  ) -> Result<DesktopValue, deno_error::JsErrorBox> {
    if self.api.is_closed(self.window_id) {
      return Err(deno_error::JsErrorBox::new(
        "BadResource",
        "printToPdf(): the window is closed",
      ));
    }
    if !self.api.supports_print_to_pdf() {
      return Err(deno_error::JsErrorBox::new(
        "NotSupported",
        "printToPdf() is not supported by this desktop backend (the raw backend has no web page)",
      ));
    }
    let output =
      check_pdf_output(&state.borrow(), options.and_then(|o| o.path))?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    self.api.print_to_pdf(
      self.window_id,
      Box::new(move |result| {
        let _ = tx.send(result);
      }),
    );
    let bytes = rx
      .await
      .map_err(|_| {
        deno_error::JsErrorBox::generic("print_to_pdf callback dropped")
      })?
      .map_err(deno_error::JsErrorBox::generic)?;
    if let Some((fs, path)) = output {
      let permissions = state
        .borrow()
        .borrow::<ende_permissions::PermissionsContainer>()
        .clone();
      write_pdf(&permissions, fs, path, &bytes).await?;
    }
    Ok(DesktopValue::Binary(bytes))
  }

  fn set_application_menu(&self, #[serde] menu: Vec<MenuItem>) {
    self.api.set_application_menu(self.window_id, menu);
  }

  fn show_context_menu(
    &self,
    #[smi] x: i32,
    #[smi] y: i32,
    #[serde] menu: Vec<MenuItem>,
  ) {
    self.api.show_context_menu(self.window_id, x, y, menu);
  }

  fn get_native_window(
    &self,
    state: &OpState,
    scope: &mut v8::PinScope<'_, '_>,
  ) -> Result<v8::Global<v8::Object>, deno_error::JsErrorBox> {
    let instance = state
      .try_borrow::<ende_webgpu::Instance>()
      .ok_or_else(|| {
        deno_error::JsErrorBox::type_error(
          "Cannot create surface outside of WebGPU context. Did you forget to call `navigator.gpu.requestAdapter()`?",
        )
      })?
      .clone();

    let api = self.api.clone();
    let window_id = self.window_id;

    // Hoisted out of the `surface.try_get` closure so the
    // `get_raw_window_handle` failure path can bubble before we ever
    // touch wgpu (and can't unwind across the laufey C ABI). It also stays on
    // this thread rather than moving into the UI-thread hop below: laufey's
    // winit backend blocks the caller until the UI thread has created the
    // window, so asking from the UI thread would stall it.
    let (win_handle, display_handle) = api.get_raw_window_handle(window_id)?;

    let result = self.surface.try_get(scope, move |_| {
      // SAFETY: The raw handles are valid for the lifetime of the OS window.
      // `BrowserWindow.close()` is suppressed (downgraded to hide) once a
      // surface has been taken (`surface_taken`), and the OS window outlives
      // both the cached `SameObject<UnsafeWindowSurface>` and the
      // BrowserWindow itself, so the handles remain valid for the surface's
      // lifetime.
      let surface_id = unsafe {
        create_surface_on_ui_thread(
          &*api,
          &instance,
          win_handle,
          display_handle,
        )
      }
      .map_err(|e| {
        deno_error::JsErrorBox::generic(format!(
          "failed to create wgpu surface: {e}"
        ))
      })?;
      let (width, height) = api.get_window_size(window_id);
      Ok::<_, deno_error::JsErrorBox>(ende_canvas::byow::UnsafeWindowSurface {
        data: std::rc::Rc::new(RefCell::new(
          ende_webgpu::canvas::SurfaceData {
            id: surface_id,
            width: width as u32,
            height: height as u32,
            instance,
          },
        )),
        active_context: Default::default(),
      })
    })?;
    // Only suppress close() once the surface is actually live. If
    // surface creation failed above, the window is still safe to close.
    self.surface_taken.set(true);
    self.api.set_surface_attached(self.window_id);
    Ok(result)
  }
}

/// Checks the `path` of `BrowserWindow.printToPdf()` the way `Ende.writeFile`
/// checks its path, before anything is rendered, so a denied write fails fast.
/// Returns where to write the PDF, or `None` when there is no `path`.
fn check_pdf_output(
  state: &OpState,
  path: Option<String>,
) -> Result<
  Option<(ende_fs::FileSystemRc, ende_permissions::CheckedPathBuf)>,
  deno_error::JsErrorBox,
> {
  let Some(path) = path else {
    return Ok(None);
  };
  let path = state
    .borrow::<ende_permissions::PermissionsContainer>()
    .check_open(
      Cow::Owned(PathBuf::from(path)),
      ende_permissions::OpenAccessKind::Write,
      Some("BrowserWindow.printToPdf()"),
    )
    .map_err(deno_error::JsErrorBox::from_err)?
    .into_owned();
  Ok(Some((
    state.borrow::<ende_fs::FileSystemRc>().clone(),
    path,
  )))
}

/// Writes a rendered PDF to a path `check_pdf_output` allowed, through the
/// runtime's file system like `Ende.writeFile`. The backend never writes it.
async fn write_pdf(
  permissions: &ende_permissions::PermissionsContainer,
  fs: ende_fs::FileSystemRc,
  path: ende_permissions::CheckedPathBuf,
  bytes: &[u8],
) -> Result<(), deno_error::JsErrorBox> {
  let display = path.display().to_string();
  let options = ende_fs::OpenOptions::write(true, false, false, None);
  match fs
    .clone()
    .write_file_async(path.clone(), options, bytes.to_vec().into())
    .await
  {
    // If the path changed between check and open, check where it led and
    // try once more there, as `Ende.writeFile` does.
    Err(ende_fs::FsError::Moved(real)) => {
      let real = ende_fs::verified::recheck_moved(
        permissions,
        real,
        &path.as_checked_path(),
        ende_permissions::OpenAccessKind::Write,
        "BrowserWindow.printToPdf()",
      )
      .map_err(deno_error::JsErrorBox::from_err)?;
      fs.write_file_async(real, options, bytes.to_vec().into())
        .await
    }
    result => result,
  }
  .map_err(|err| {
    let err = ende_fs::FsOpsError::from(err);
    deno_error::JsErrorBox::new(
      deno_error::JsErrorClass::get_class(&err),
      format!("{err}: printToPdf '{display}'"),
    )
  })
}

#[derive(FromV8)]
struct BrowserWindowOptions {
  title: Option<String>,
  width: Option<i32>,
  height: Option<i32>,
  x: Option<i32>,
  y: Option<i32>,
  resizable: Option<bool>,
  always_on_top: Option<bool>,
  opacity: Option<f64>,
  frameless: Option<bool>,
  no_activate: Option<bool>,
  transparent_titlebar: Option<bool>,
  transparent: Option<bool>,
  visible: Option<bool>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MenuItem {
  Item {
    label: String,
    id: Option<String>,
    accelerator: Option<String>,
    enabled: bool,
    /// Checkmark next to the item. All platforms.
    #[serde(default)]
    checked: bool,
    /// PNG-encoded image bytes shown next to the label. macOS and
    /// Windows only.
    #[serde(with = "serde_bytes", default)]
    icon: Option<Vec<u8>>,
    /// Tooltip shown on hover. macOS only.
    tooltip: Option<String>,
  },
  Submenu {
    label: String,
    items: Vec<MenuItem>,
  },
  Separator,
  Role {
    role: String,
  },
}

/// State for the auto-update system, placed into OpState at init.
pub struct AutoUpdateState {
  /// Path to the currently running dylib on disk.
  pub dylib_path: std::path::PathBuf,
  /// App version from metadata (ende.json `version` field).
  pub app_version: Option<String>,
  /// Whether we rolled back from a failed update on this launch.
  pub rolled_back: bool,
  /// Set only in the first run of a just-applied update, the only launch that
  /// may confirm it.
  pub update_trial: Option<Arc<UpdateTrial>>,
  /// The release URL and key built into the app (ende.json
  /// `desktop.release`), when it has a key. Only a manifest signed with that
  /// key can then stage an update.
  pub pinned: Option<PinnedRelease>,
  /// (Ende only.) The [`BundleHasher`] hash of the app's resources and
  /// sidecars, built in. `None` for an app with no record of them.
  pub bundle_hash: Option<String>,
}

/// (Ende only.) Hashes a desktop app's bundled files (`desktop.resources`
/// and `desktop.sidecars`) for one target, so the updater can tell whether a
/// release changes them: a patch only updates the runtime library.
///
/// The hash is the SHA-256 of a sequence of fields, each its length as a
/// little-endian `u64` followed by its bytes: first the tag
/// `ende-desktop-bundle-v1`, then one record per file, in the order the
/// caller feeds them (resources sorted by destination, then sidecars sorted
/// by name; see `bundle_hash` in the CLI). A resource is the fields
/// `resource`, its `/`-separated destination and its contents. A sidecar is
/// `sidecar`, its name, its file name and its contents, or, with
/// entitlements, `sidecar+entitlements`, its name, its file name, the
/// entitlements file's contents and its contents.
pub struct BundleHasher(sha2::Sha256);

impl Default for BundleHasher {
  fn default() -> Self {
    use sha2::Digest;
    let mut hasher = Self(sha2::Sha256::new());
    hasher.field(b"ende-desktop-bundle-v1");
    hasher
  }
}

impl BundleHasher {
  fn field(&mut self, bytes: &[u8]) {
    use sha2::Digest;
    self.0.update((bytes.len() as u64).to_le_bytes());
    self.0.update(bytes);
  }

  pub fn resource(&mut self, destination: &str, contents: &[u8]) {
    self.field(b"resource");
    self.field(destination.as_bytes());
    self.field(contents);
  }

  pub fn sidecar(
    &mut self,
    name: &str,
    file_name: &str,
    entitlements: Option<&[u8]>,
    contents: &[u8],
  ) {
    match entitlements {
      Some(entitlements) => {
        self.field(b"sidecar+entitlements");
        self.field(name.as_bytes());
        self.field(file_name.as_bytes());
        self.field(entitlements);
      }
      None => {
        self.field(b"sidecar");
        self.field(name.as_bytes());
        self.field(file_name.as_bytes());
      }
    }
    self.field(contents);
  }

  /// The hash, lowercase hex.
  pub fn finish(self) -> String {
    use sha2::Digest;
    faster_hex::hex_string(&self.0.finalize())
  }
}

/// (Ende only.) The [`BundleHasher`] hash of an app with no resources and no
/// sidecars.
pub fn empty_bundle_hash() -> String {
  BundleHasher::default().finish()
}

/// ende.json `desktop.release.baseUrl` and `desktop.release.publicKey`, as
/// built into the app.
#[derive(Clone, Debug)]
pub struct PinnedRelease {
  pub base_url: String,
  /// Ed25519 public key, decoded and checked at build.
  pub public_key: [u8; 32],
}

impl PinnedRelease {
  pub fn public_key_b64(&self) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(self.public_key)
  }
}

/// What a just-applied update's trial launch owes: the `.update-ok` sentinel
/// beside the dylib, which keeps the update on the next launch.
///
/// Only the trial launch has one. Any other launch would confirm an update it
/// never ran: the old code still running after a failed re-exec, or a launch
/// after a rollback that couldn't be written. Writing the sentinel on every
/// launch also put a stray file inside the app bundle's `Contents/MacOS/`,
/// which invalidates the bundle's code signature and even blocks re-signing
/// (#36418).
///
/// The standalone runtime confirms once the main module has evaluated and the
/// event loop has turned once more, or when the app exits with code 0 (see
/// `UpdateLaunch` in cli/rt_desktop/lib.rs).
pub struct UpdateTrial {
  sentinel: PathBuf,
  confirmed: AtomicBool,
  /// An uncaught error has started the desktop error exit.
  exiting_on_error: AtomicBool,
}

impl UpdateTrial {
  pub fn new(dylib_path: &Path) -> Arc<Self> {
    let ext = dylib_path.extension().unwrap_or_default().to_string_lossy();
    Arc::new(Self {
      sentinel: dylib_path.with_extension(format!("{ext}.update-ok")),
      confirmed: AtomicBool::new(false),
      exiting_on_error: AtomicBool::new(false),
    })
  }

  /// Records that an uncaught error has started the desktop error exit, so
  /// [`Self::confirm_after_startup`] doesn't confirm.
  pub fn exiting_on_error(&self) {
    self.exiting_on_error.store(true, Ordering::SeqCst);
  }

  /// The confirmation once the main module has evaluated: [`Self::confirm`],
  /// unless an uncaught error has started the desktop error exit.
  pub fn confirm_after_startup(&self) {
    if !self.exiting_on_error.load(Ordering::SeqCst) {
      self.confirm();
    }
  }

  /// Writes `.update-ok`, the first time only.
  #[allow(
    clippy::disallowed_methods,
    reason = "privileged auto-update sentinel write next to the dylib, outside any user sandbox"
  )]
  pub fn confirm(&self) {
    if !self.confirmed.swap(true, Ordering::SeqCst) {
      let _ = std::fs::write(&self.sentinel, b"ok");
    }
  }
}

/// Hex-decoded length of a SHA-256 digest.
const SHA256_HEX_LEN: usize = 64;

fn dylib_magic_ok(bytes: &[u8]) -> bool {
  if bytes.len() < 4 {
    return false;
  }
  let m = &bytes[..4];
  // Mach-O (32/64 BE/LE), Mach-O fat, ELF, PE/COFF (MZ).
  matches!(
    m,
    [0xFE, 0xED, 0xFA, 0xCE]
      | [0xFE, 0xED, 0xFA, 0xCF]
      | [0xCE, 0xFA, 0xED, 0xFE]
      | [0xCF, 0xFA, 0xED, 0xFE]
      | [0xCA, 0xFE, 0xBA, 0xBE]
      | [0xCA, 0xFE, 0xBA, 0xBF]
      | [0x7F, b'E', b'L', b'F']
  ) || m.starts_with(b"MZ")
}

/// Stages `patch_bytes` if the update manifest offers it (see
/// [`verify_and_stage`]). Returns whether an update was staged: a manifest for
/// the running version stages nothing.
#[op2(fast)]
pub fn op_desktop_apply_patch(
  state: &mut OpState,
  #[string] base_url: &str,
  #[buffer] manifest: &[u8],
  #[string] signature_b64: &str,
  #[string] public_key_b64: &str,
  #[buffer] patch_bytes: &[u8],
) -> Result<bool, deno_error::JsErrorBox> {
  let update_state =
    state.try_borrow::<AutoUpdateState>().ok_or_else(|| {
      deno_error::JsErrorBox::generic("Auto-update state not initialized")
    })?;
  let staged = verify_and_stage(
    update_state,
    &UpdateRequest {
      base_url,
      manifest,
      signature_b64,
      public_key_b64,
      patch: patch_bytes,
    },
  )?;
  if let Some(update_path) = &staged {
    log::info!(
      "Update written to {}. Will be applied on next launch.",
      update_path.display()
    );
  }
  Ok(staged.is_some())
}

/// Ende's own version scheme, `YYYY.MM.DD[.N]`.
#[path = "../../cli/lib/chronver.rs"]
mod chronver;

/// An app version the updater can order. A version that is ChronVer is
/// ChronVer, even if it is also valid semver (`2026.12.02`).
enum AppVersion {
  ChronVer(chronver::ChronVer),
  Semver(deno_semver::Version),
}

impl AppVersion {
  fn parse(version: &str) -> Option<Self> {
    match chronver::ChronVer::parse(version) {
      Ok(version) => Some(Self::ChronVer(version)),
      Err(_) => deno_semver::Version::parse_standard(version)
        .ok()
        .map(Self::Semver),
    }
  }
}

/// How app version `offered` orders against `running`: by date when both are
/// ChronVer (`YYYY.MM.DD[.N]`, as Ende's own), by precedence when both are
/// semver (ignoring build metadata). `None` across schemes, or when either
/// is neither.
fn compare_app_versions(
  offered: &str,
  running: &str,
) -> Option<std::cmp::Ordering> {
  match (AppVersion::parse(offered)?, AppVersion::parse(running)?) {
    (AppVersion::ChronVer(offered), AppVersion::ChronVer(running)) => {
      Some(offered.cmp(&running))
    }
    (AppVersion::Semver(offered), AppVersion::Semver(running)) => {
      Some(offered.cmp(&running))
    }
    _ => None,
  }
}

/// Whether the updater can order `version`: ChronVer or semver. A build with
/// an update key requires one.
pub fn is_orderable_app_version(version: &str) -> bool {
  AppVersion::parse(version).is_some()
}

/// What the auto-update module hands the patch op.
struct UpdateRequest<'a> {
  /// The release URL the manifest and patch were fetched from.
  base_url: &'a str,
  /// The exact bytes of the manifest: the `signed` string of a signed
  /// `latest.json`, or all of an unsigned one.
  manifest: &'a [u8],
  /// Base64 Ed25519 signature over `manifest`; empty when unsigned.
  signature_b64: &'a str,
  /// The `publicKey` option of `Ende.autoUpdate`; empty when not given.
  public_key_b64: &'a str,
  patch: &'a [u8],
}

/// Verifies the manifest of `update` and stages its patch with the hashes the
/// manifest gives for the running version, never hashes from JS. Returns the
/// staged path, or `None` when the manifest is for the running version.
///
/// With a key built into the app, the manifest must be signed with it and
/// fetched from the release URL built in, and a `publicKey` option must be
/// that key. Without one, an unsigned manifest is accepted (TLS and the patch
/// hashes are all that protect it), unless a `publicKey` option was given.
/// Either way an update older than the running version is refused.
fn verify_and_stage(
  state: &AutoUpdateState,
  update: &UpdateRequest,
) -> Result<Option<PathBuf>, deno_error::JsErrorBox> {
  let Some((sha256, target_sha256)) = verify_manifest(state, update)? else {
    return Ok(None);
  };
  stage_patch(&state.dylib_path, update.patch, &sha256, &target_sha256)
    .map(Some)
}

/// The patch hashes the verified manifest of `update` gives for the running
/// version, or `None` when it's for the running version.
fn verify_manifest(
  state: &AutoUpdateState,
  update: &UpdateRequest,
) -> Result<Option<(String, String)>, deno_error::JsErrorBox> {
  fn error(message: String) -> deno_error::JsErrorBox {
    deno_error::JsErrorBox::generic(format!("Auto-update: {message}"))
  }
  fn decode_public_key(public_key_b64: &str) -> Option<[u8; 32]> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
      .decode(public_key_b64)
      .ok()?
      .try_into()
      .ok()
  }

  let signature = update.signature_b64.trim();
  let public_key = update.public_key_b64.trim();
  let verified = match &state.pinned {
    Some(pinned) => {
      if update.base_url.trim_end_matches('/')
        != pinned.base_url.trim_end_matches('/')
      {
        return Err(error(format!(
          "the update URL {} isn't the one pinned at build ({})",
          update.base_url, pinned.base_url
        )));
      }
      if !public_key.is_empty()
        && decode_public_key(public_key) != Some(pinned.public_key)
      {
        return Err(error(
          "the publicKey option isn't the key pinned at build".to_string(),
        ));
      }
      Some(verify_ed25519(
        &pinned.public_key,
        signature,
        update.manifest,
      ))
    }
    None if public_key.is_empty() => None,
    None => Some(verify_ed25519_b64(public_key, signature, update.manifest)),
  };
  match verified {
    Some(_) if signature.is_empty() => {
      return Err(error(
        "the manifest isn't signed, but the app only takes signed updates"
          .to_string(),
      ));
    }
    Some(false) => {
      return Err(error("manifest signature verification failed".to_string()));
    }
    _ => {}
  }

  #[derive(serde::Deserialize)]
  struct Manifest {
    version: String,
    #[serde(default)]
    patches: HashMap<String, ende_core::serde_json::Value>,
  }
  let manifest: Manifest =
    ende_core::serde_json::from_slice(update.manifest)
      .map_err(|e| error(format!("invalid manifest: {e}")))?;
  let app_version = state.app_version.as_deref().ok_or_else(|| {
    error("the app has no version (ende.json `version`)".to_string())
  })?;
  match compare_app_versions(&manifest.version, app_version) {
    Some(std::cmp::Ordering::Less) => {
      return Err(error(format!(
        "the manifest offers {}, older than the running {app_version}; not downgrading",
        manifest.version
      )));
    }
    Some(std::cmp::Ordering::Equal) => return Ok(None),
    Some(std::cmp::Ordering::Greater) => {}
    None if state.pinned.is_some() => {
      return Err(error(format!(
        "can't tell whether {} is older than the running {app_version}: both must be ChronVer (YYYY.MM.DD[.N]) or both semver versions",
        manifest.version
      )));
    }
    // Without a key, as before: only the running version is skipped.
    None if manifest.version == app_version => return Ok(None),
    None => {}
  }
  let entry = manifest.patches.get(app_version).ok_or_else(|| {
    error(format!(
      "no patch for {app_version} in the manifest for {}",
      manifest.version
    ))
  })?;
  let hash = |key: &str| {
    entry
      .get(key)
      .and_then(ende_core::serde_json::Value::as_str)
      .unwrap_or_default()
      .to_string()
  };
  // (Ende only.) A patch only updates the runtime library, so a release
  // whose resources or sidecars differ from the running app's needs a full
  // install. An entry without `bundleHash` (written before it existed) isn't
  // checked. An app with no hash built in has no bundled files, so it takes
  // only a release that has none either.
  if entry.get("bundleHash").is_some() {
    let offered = manifest_sha256(
      &hash("bundleHash"),
      "of the bundled resources and sidecars (bundleHash)",
    )?;
    let running = state.bundle_hash.clone().unwrap_or_else(empty_bundle_hash);
    if offered != running.to_ascii_lowercase() {
      return Err(error(format!(
        "{} changes the app's bundled resources or sidecars, which a patch can't update; reinstall the app to get {}",
        manifest.version, manifest.version
      )));
    }
  }
  Ok(Some((hash("sha256"), hash("targetSha256"))))
}

/// A manifest SHA-256, checked and lowercased.
fn manifest_sha256(
  hex: &str,
  what: &str,
) -> Result<String, deno_error::JsErrorBox> {
  let hex = hex.trim().to_ascii_lowercase();
  if hex.len() != SHA256_HEX_LEN || !hex.chars().all(|c| c.is_ascii_hexdigit())
  {
    return Err(deno_error::JsErrorBox::generic(format!(
      "Auto-update: manifest is missing a valid SHA-256 {what}"
    )));
  }
  Ok(hex)
}

fn sha256_hex(bytes: &[u8]) -> String {
  use sha2::Digest;
  faster_hex::hex_string(&sha2::Sha256::digest(bytes)).to_lowercase()
}

/// `<dylib>.update-rejected`: the SHA-256 of each update whose trial launch
/// failed and was rolled back, one per line.
pub fn rejected_updates_path(dylib_path: &Path) -> PathBuf {
  let ext = dylib_path.extension().unwrap_or_default().to_string_lossy();
  dylib_path.with_extension(format!("{ext}.update-rejected"))
}

/// Records the library at `dylib_path`, an update whose trial launch failed,
/// as rejected, so [`stage_patch`] never stages it again: the release server
/// still offers it, and the restored app would otherwise download and stage
/// it again, so every other launch would crash until the server changes.
/// Call it before the rollback restores the previous library. The record
/// goes once the app confirms a later update.
#[allow(
  clippy::disallowed_methods,
  reason = "privileged auto-update bookkeeping next to the dylib, outside any user sandbox"
)]
pub fn reject_update(dylib_path: &Path) -> std::io::Result<()> {
  use std::io::Write;
  let sha256 = sha256_hex(&std::fs::read(dylib_path)?);
  std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(rejected_updates_path(dylib_path))?
    .write_all(format!("{sha256}\n").as_bytes())
}

/// Whether the update whose library has SHA-256 `sha256` was rolled back.
#[allow(
  clippy::disallowed_methods,
  reason = "privileged auto-update bookkeeping next to the dylib, outside any user sandbox"
)]
fn is_rejected_update(dylib_path: &Path, sha256: &str) -> bool {
  std::fs::read_to_string(rejected_updates_path(dylib_path))
    .is_ok_and(|rejected| rejected.lines().any(|line| line.trim() == sha256))
}

/// Applies `patch_bytes` to the dylib at `dylib_path` and writes the result to
/// `<dylib>.update`, which the next launch swaps in. Returns that path.
///
/// Both the patch and the patched library must match the manifest's SHA-256s
/// (`sha256` and `targetSha256` in its patch entry). The patch hash alone
/// isn't enough: a patch applied to a dylib other than the one it was made
/// from gives a wrong library, which bspatch doesn't notice. That happens when
/// the code running isn't the dylib on disk, e.g. after a swapped-in update
/// whose restart failed. Nothing is written unless both match.
#[allow(
  clippy::disallowed_methods,
  reason = "privileged auto-update op writes the live dylib outside any user's sandbox by design"
)]
fn stage_patch(
  dylib_path: &Path,
  patch_bytes: &[u8],
  expected_sha256: &str,
  expected_target_sha256: &str,
) -> Result<PathBuf, deno_error::JsErrorBox> {
  // Verify the patch bytes against the SHA-256 declared in the manifest before
  // we trust them with `bspatch`. Without this, anyone who can MITM the patch
  // download (or compromise the release host) could deliver arbitrary native
  // code. The hash itself is only as trustworthy as the manifest delivery
  // (TLS) and, when configured, the manifest signature (`verify_manifest`).
  let expected_sha256 = manifest_sha256(expected_sha256, "patch hash")?;
  let expected_target_sha256 =
    manifest_sha256(expected_target_sha256, "of the patched library")?;
  if is_rejected_update(dylib_path, &expected_target_sha256) {
    return Err(deno_error::JsErrorBox::generic(format!(
      "Auto-update: the update to the library with SHA-256 {expected_target_sha256} failed to start and was rolled back; not installing it again"
    )));
  }
  let actual_sha256 = sha256_hex(patch_bytes);
  if actual_sha256 != expected_sha256 {
    return Err(deno_error::JsErrorBox::generic(format!(
      "Auto-update: patch SHA-256 mismatch (expected {expected_sha256}, got {actual_sha256})"
    )));
  }

  let original = std::fs::read(dylib_path).map_err(|e| {
    deno_error::JsErrorBox::generic(format!(
      "Failed to read dylib at {}: {}",
      dylib_path.display(),
      e
    ))
  })?;

  let patcher = qbsdiff::Bspatch::new(patch_bytes).map_err(|e| {
    deno_error::JsErrorBox::generic(format!("Invalid patch: {}", e))
  })?;
  let target_size = patcher.hint_target_size() as usize;
  let mut patched = Vec::with_capacity(target_size);
  patcher
    .apply(&original, std::io::Cursor::new(&mut patched))
    .map_err(|e| {
      deno_error::JsErrorBox::generic(format!("bspatch failed: {}", e))
    })?;

  let patched_sha256 = sha256_hex(&patched);
  if patched_sha256 != expected_target_sha256 {
    return Err(deno_error::JsErrorBox::generic(format!(
      "Auto-update: patched library SHA-256 mismatch (expected {expected_target_sha256}, got {patched_sha256}); the patch doesn't fit the library at {}",
      dylib_path.display()
    )));
  }

  // Sanity-check the patched bytes look like a real native binary. The hash
  // check above already pins them; this catches a manifest that pins an
  // empty or malformed file.
  if !dylib_magic_ok(&patched) {
    return Err(deno_error::JsErrorBox::generic(
      "Auto-update: patched dylib does not look like a native binary",
    ));
  }

  let update_path = dylib_path.with_extension(format!(
    "{}.update",
    dylib_path.extension().unwrap_or_default().to_string_lossy()
  ));
  std::fs::write(&update_path, &patched).map_err(|e| {
    deno_error::JsErrorBox::generic(format!(
      "Failed to write update to {}: {}",
      update_path.display(),
      e
    ))
  })?;
  Ok(update_path)
}

/// Verify an Ed25519 signature over `message` using the base64-encoded
/// 32-byte public key and base64-encoded 64-byte signature. Inner pure
/// function so it's directly callable from unit tests.
fn verify_ed25519_b64(
  public_key_b64: &str,
  signature_b64: &str,
  message: &[u8],
) -> bool {
  use base64::Engine;
  let engine = base64::engine::general_purpose::STANDARD;
  let Ok(pk_bytes) = engine.decode(public_key_b64.trim()) else {
    return false;
  };
  let Ok(pk_arr): Result<[u8; 32], _> = pk_bytes.as_slice().try_into() else {
    return false;
  };
  verify_ed25519(&pk_arr, signature_b64, message)
}

/// [`verify_ed25519_b64`] with the public key already decoded.
fn verify_ed25519(
  public_key: &[u8; 32],
  signature_b64: &str,
  message: &[u8],
) -> bool {
  use base64::Engine;
  let Ok(sig_bytes) =
    base64::engine::general_purpose::STANDARD.decode(signature_b64.trim())
  else {
    return false;
  };
  let Ok(sig_arr): Result<[u8; 64], _> = sig_bytes.as_slice().try_into() else {
    return false;
  };
  let Ok(verifying_key) = ed25519_dalek::VerifyingKey::from_bytes(public_key)
  else {
    return false;
  };
  let signature = ed25519_dalek::Signature::from_bytes(&sig_arr);
  verifying_key.verify_strict(message, &signature).is_ok()
}

#[op2]
#[serde]
async fn op_desktop_recv_event(
  state: std::rc::Rc<std::cell::RefCell<OpState>>,
) -> Option<DesktopEvent> {
  let rx = {
    let s = state.borrow();
    s.try_borrow::<DesktopEventReceiver>().cloned()
  };
  if let Some(rx) = rx {
    rx.recv().await
  } else {
    std::future::pending().await
  }
}

/// Called by the desktop error handler when an uncaught error starts the
/// error exit: an update on trial must not be confirmed after that. User code
/// can call it too, which only does what an uncaught error at startup does.
#[op2(fast)]
pub fn op_desktop_exiting_on_error(state: &mut OpState) {
  if let Some(trial) = state
    .try_borrow::<AutoUpdateState>()
    .and_then(|s| s.update_trial.as_ref())
  {
    trial.exiting_on_error();
  }
}

#[op2]
fn op_desktop_resolve_bind_call(
  state: &mut OpState,
  #[smi] call_id: u32,
  #[serde] result: DesktopValue,
) {
  if let Some(responses) = state.try_borrow::<PendingBindResponses>()
    && let Some(tx) = responses.0.lock().unwrap().remove(&call_id)
  {
    let _ = tx.send(Ok(result));
  }
}

/// DESKTOP_JS's answer to a `CloseRequested` event: `close` is true when no
/// `close` listener called `preventDefault()` and nothing else will close
/// the window (it has no `BrowserWindow`).
#[op2(fast)]
fn op_desktop_answer_close_request(
  state: &mut OpState,
  #[smi] window_id: u32,
  close: bool,
) {
  if let Some(api) = state.try_borrow::<Arc<dyn DesktopApi>>() {
    if close {
      api.close_window(window_id);
    } else {
      api.answer_close_request(window_id);
    }
  }
}

#[op2(fast)]
fn op_desktop_reject_bind_call(
  state: &mut OpState,
  #[smi] call_id: u32,
  #[string] error: String,
) {
  if let Some(responses) = state.try_borrow::<PendingBindResponses>()
    && let Some(tx) = responses.0.lock().unwrap().remove(&call_id)
  {
    let _ = tx.send(Err(error));
  }
}

#[op2(fast)]
pub fn op_desktop_init(
  state: &mut OpState,
  scope: &mut v8::PinScope<'_, '_>,
  webidl_brand: v8::Local<v8::Value>,
  set_event_target_data: v8::Local<v8::Function>,
) -> Result<(), deno_error::JsErrorBox> {
  // The setup is trusted by every desktop constructor, so only the first
  // call (from DESKTOP_JS) may install it.
  if state.has::<EventTargetSetup>() {
    return Err(deno_error::JsErrorBox::type_error(
      "op_desktop_init has already been called",
    ));
  }
  state.put(EventTargetSetup {
    brand: v8::Global::new(scope, webidl_brand),
    set_event_target_data: v8::Global::new(scope, set_event_target_data),
  });
  Ok(())
}

#[op2(fast)]
fn op_desktop_alert(
  state: &mut OpState,
  #[string] title: &str,
  #[string] message: &str,
) {
  if let Some(api) = state.try_borrow::<Arc<dyn DesktopApi>>() {
    api.alert(title, message);
  }
}

/// True while an error dialog is on screen. Single-flight at the native
/// boundary: this op sits on `core.ops` and survives `removeImportedOps()`,
/// so it is reachable by any code in the runtime, not only the error handler
/// that respects its own `_exiting` flag. Without a guard here, a loop
/// calling it directly would park an unbounded number of pool threads, each
/// in a modal dialog nobody may ever dismiss.
static ERROR_DIALOG_SHOWING: std::sync::atomic::AtomicBool =
  std::sync::atomic::AtomicBool::new(false);

/// Clears [`ERROR_DIALOG_SHOWING`] on every exit path, including a panic
/// inside `DesktopApi::alert` — a plain `store` after the call would leave
/// the flag stuck at `true` for the rest of the process, suppressing every
/// later error dialog.
struct ErrorDialogGuard;

impl Drop for ErrorDialogGuard {
  fn drop(&mut self) {
    ERROR_DIALOG_SHOWING.store(false, std::sync::atomic::Ordering::SeqCst);
  }
}

/// How long to wait for the error dialog before exiting anyway.
///
/// The wait is what holds the process open long enough for the dialog to be
/// read, but it must not be unbounded: when the dialog can't be seen or
/// clicked (hidden window, no display, a CI runner) nothing would ever
/// resolve it, and an unhandled rejection would leave the process up for
/// good. The message reaches stderr before the dialog is ever requested, so
/// timing out loses nothing except the click.
const ERROR_DIALOG_TIMEOUT: std::time::Duration =
  std::time::Duration::from_secs(60);

/// Non-blocking variant of `op_desktop_alert` for runtime error reporting.
///
/// `DesktopApi::alert` blocks its calling thread until the dialog is
/// dismissed. Calling it straight from the `error`/`unhandledrejection`
/// handlers parked the JS thread, freezing the whole runtime — timers,
/// servers, signal handlers — until someone clicked the dialog, and forever
/// if nobody could (hidden window, headless child; #36393). SIGTERM was
/// ignored too, since its handler is JS on the parked thread.
///
/// Running the dialog on the blocking pool and awaiting it keeps the event
/// loop running while it is up. The returned promise is load-bearing: it is
/// what holds the process open until the dialog is dismissed. The JS caller
/// `preventDefault()`s the event and exits once this resolves — a
/// fire-and-forget op would instead let the runtime tear down the instant
/// the handler returned, cutting the dialog off before it appeared.
///
/// Thread-safety: `DesktopApi::alert` may be called from any thread. In a
/// packaged desktop app the Ende runtime already runs on its own
/// `ende-desktop-runtime` thread (`run_on_runtime_thread` in
/// `cli/rt_desktop`), never the laufey UI thread, so every existing
/// `op_desktop_alert` call is already an off-UI-thread call; the backend
/// marshals the dialog onto the UI thread and blocks the caller until it is
/// dismissed (the core dump in #36393 shows exactly that — JS thread parked
/// in `ShowDialog`, GTK thread in `gtk_dialog_run`). The pool thread used
/// here is in the same position the JS thread was, not a new kind of caller.
#[op2]
async fn op_desktop_alert_async(
  state: std::rc::Rc<std::cell::RefCell<OpState>>,
  #[string] title: String,
  #[string] message: String,
) {
  use std::sync::atomic::Ordering;
  let api = {
    let s = state.borrow();
    s.try_borrow::<Arc<dyn DesktopApi>>().cloned()
  };
  let Some(api) = api else {
    // No backend wired up (snapshot build or non-desktop runtime). There is
    // no dialog to wait for, so resolve immediately and let the caller get
    // on with exiting.
    return;
  };
  if ERROR_DIALOG_SHOWING.swap(true, Ordering::SeqCst) {
    // A dialog is already up. The message has already reached stderr, so
    // dropping this one loses nothing — and resolving rather than queueing
    // keeps a caller in a loop from parking a thread per call.
    return;
  }
  let dialog = ende_core::unsync::spawn_blocking(move || {
    let _guard = ErrorDialogGuard;
    api.alert(&title, &message);
  });
  // Three ways out, all of which must let the caller exit: dismissed, the
  // backend panicked (join error), or nobody could click it.
  //
  // The timeout bounds the *wait*, not the dialog. A `spawn_blocking` task
  // can't be cancelled, so on timeout the pool thread stays inside
  // `api.alert` until it returns — which in that case is never — and
  // `ErrorDialogGuard` therefore never drops, leaving
  // `ERROR_DIALOG_SHOWING` set for the rest of the process. That is the
  // safe direction: it means no later caller can park a second thread. The
  // caller exits either way, which is the point.
  let _ = tokio::time::timeout(ERROR_DIALOG_TIMEOUT, dialog).await;
}

struct ErrorReportConfig {
  url: String,
  app_version: Option<String>,
}

static ERROR_REPORT_CONFIG: OnceLock<ErrorReportConfig> = OnceLock::new();

/// Store the error reporting URL and app version so the panic hook can
/// send reports without access to OpState.
pub fn set_error_report_config(url: String, app_version: Option<String>) {
  let _ = ERROR_REPORT_CONFIG.set(ErrorReportConfig { url, app_version });
}

/// Returns the error reporting URL and app version, if configured.
pub fn error_report_config() -> Option<(&'static str, Option<&'static str>)> {
  ERROR_REPORT_CONFIG
    .get()
    .map(|c| (c.url.as_str(), c.app_version.as_deref()))
}

/// Stash of the `OpState` HTTP client for the panic-hook path. The panic
/// hook can't reach `OpState`, so we capture a client when the runtime
/// initializes error reporting and reuse it from both code paths. This
/// keeps a single TLS configuration (the user's roots) — earlier the panic
/// path constructed an ad-hoc `reqwest`/`fetch` client that bypassed it.
static ERROR_REPORT_CLIENT: OnceLock<ende_fetch::Client> = OnceLock::new();

/// Capture the OpState HTTP client for use by the panic hook.
pub fn set_error_report_client(client: ende_fetch::Client) {
  let _ = ERROR_REPORT_CLIENT.set(client);
}

#[allow(
  clippy::disallowed_methods,
  reason = "best-effort panic-hook error-report append; path is operator-configured via `error_reporting_url` and FileSystem trait isn't reachable from a panic hook"
)]
fn append_to_file(path: &Path, body: &str) {
  let mut line = body.to_string();
  line.push('\n');
  let _ = std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(path)
    .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

fn post_error_report(client: ende_fetch::Client, url: String, body: String) {
  let _ = std::thread::spawn(move || {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
      .enable_io()
      .enable_time()
      .build()
    else {
      return;
    };
    runtime.block_on(async move {
      let Ok(uri) = url.parse::<http::Uri>() else {
        return;
      };
      let mut req = http::Request::new(ende_fetch::ReqBody::full(body.into()));
      *req.method_mut() = http::Method::POST;
      *req.uri_mut() = uri;
      req.headers_mut().insert(
        http::header::CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
      );
      let _ = client.send(req).await;
    });
  })
  .join();
}

/// Send a JSON error report to the given URL. Best-effort — never panics.
/// Accepts only `file://` and `https://`. Plain `http://` is rejected:
/// error reports usually carry stack traces and runtime context, so
/// anyone on-path could read them. A bare path (or any unparseable
/// string) is also rejected — previously such inputs were silently
/// treated as a local file path, which let a malformed metadata field
/// land error reports at an attacker-chosen location on disk.
pub fn send_error_report(url: &str, body: &str) {
  let Ok(parsed) = ende_core::url::Url::parse(url) else {
    log::warn!(
      "desktop: error_reporting_url is not a valid URL ({:?}); dropping report",
      url,
    );
    return;
  };

  match parsed.scheme() {
    "file" => {
      // `url_to_file_path` rejects `file://host/...` URLs (non-local),
      // so a local path is the only way to reach `append_to_file`.
      let Ok(path) = deno_path_util::url_to_file_path(&parsed) else {
        log::warn!(
          "desktop: error_reporting_url file:// URL is not a local path ({:?}); dropping report",
          url,
        );
        return;
      };
      append_to_file(&path, body);
    }
    "https" => {
      let Some(client) = ERROR_REPORT_CLIENT.get().cloned() else {
        log::warn!(
          "desktop: error-report HTTP client not initialized; dropping report"
        );
        return;
      };
      post_error_report(client, parsed.to_string(), body.to_string());
    }
    other => {
      log::warn!(
        "desktop: refusing to send error report over '{other}' (file:// or https:// only); dropping report",
      );
    }
  }
}

#[op2(fast)]
fn op_desktop_send_error_report(state: &mut OpState, #[string] body: &str) {
  // The report destination is operator config — it is baked into the app at
  // build time (`error_reporting_url`) and stored in `ERROR_REPORT_CONFIG`.
  // It is deliberately NOT accepted from JS: this op is exposed on
  // `core.ops` and survives `removeImportedOps()`, so any (untrusted) code
  // in the runtime can call it. Trusting a caller-supplied URL would turn
  // this into an unrestricted file-append (`file://`) or network-POST
  // (`https://`) primitive that bypasses the `--allow-write`/`--allow-net`
  // permission checks every other fs/net op performs.
  let Some((url, _)) = error_report_config() else {
    // No reporting URL configured (e.g. plain `ende run`, or a desktop app
    // that didn't set one) — there is nowhere to send, so do nothing.
    return;
  };
  // Make sure the panic-hook path has a client too. The OpState client is
  // the one configured with the user's TLS roots/permissions, so we share
  // it across both code paths instead of creating an ad-hoc client.
  if ERROR_REPORT_CLIENT.get().is_none()
    && let Ok(client) = ende_fetch::get_or_create_client_from_state(state)
  {
    set_error_report_client(client);
  }
  send_error_report(url, body);
}

#[op2(fast)]
fn op_desktop_confirm(state: &mut OpState, #[string] message: &str) -> bool {
  // Sync op: web `confirm()` returns a boolean, not a Promise. The
  // backend's `confirm` blocks the calling thread inside the platform's
  // modal run loop (NSAlert runModal / MessageBoxW / gtk_dialog_run /
  // rfd) which itself pumps OS events, so other windows stay responsive
  // while the dialog is up.
  match state.try_borrow::<Arc<dyn DesktopApi>>() {
    Some(api) => api.confirm("", message),
    None => false,
  }
}

#[op2]
#[string]
fn op_desktop_prompt(
  state: &mut OpState,
  #[string] message: &str,
  #[string] default_value: Option<String>,
) -> Option<String> {
  // See `op_desktop_confirm` for the sync-blocking rationale.
  match state.try_borrow::<Arc<dyn DesktopApi>>() {
    Some(api) => {
      api.prompt("", message, default_value.as_deref().unwrap_or(""))
    }
    None => None,
  }
}

/// How long to wait on a clipboard call before giving up.
///
/// On X11 and Wayland there is no central clipboard store: the call is
/// serviced by whichever application owns the selection, and
/// `gtk_clipboard_wait_for_text` has no timeout of its own. The blocking pool
/// these calls run on is shared and bounded, so an unbounded wait turns one
/// unresponsive peer into starvation for every other blocking task in the
/// runtime. Short enough not to strand a caller, long enough that a merely
/// slow owner still succeeds.
const CLIPBOARD_TIMEOUT: std::time::Duration =
  std::time::Duration::from_secs(5);

/// Read the clipboard's text off the JS thread.
///
/// `DesktopApi::read_clipboard_text` is synchronous, and on X11/Wayland the
/// clipboard has no central store: the read is serviced by whichever
/// application currently owns the selection, and `gtk_clipboard_wait_for_text`
/// has no timeout. An unresponsive owner therefore blocks the caller for as
/// long as it likes. Running that on the JS thread would freeze the entire
/// runtime — timers, servers, signal handlers — which is the same failure
/// mode as the error dialog in #36393, and the `Promise` this op returns to
/// `navigator.clipboard.readText()` would have made it look impossible.
///
/// Thread-safety: in a packaged desktop app the runtime already runs on its
/// own `ende-desktop-runtime` thread (`run_on_runtime_thread` in
/// `cli/rt_desktop`), never the laufey UI thread, so the existing call was
/// already an off-UI-thread one that the backend marshals; the pool thread
/// used here is in the same position, not a new kind of caller.
#[op2]
#[string]
async fn op_desktop_read_clipboard_text(
  state: std::rc::Rc<std::cell::RefCell<OpState>>,
) -> Result<Option<String>, deno_error::JsErrorBox> {
  let api = {
    let s = state.borrow();
    s.try_borrow::<Arc<dyn DesktopApi>>().cloned()
  };
  let Some(api) = api else {
    return Ok(None);
  };
  // The runtime's bounded blocking pool, not a fresh thread per call:
  // `readText()` is an ordinary API an app may poll on an interval, and
  // nothing here rate-limits it.
  //
  // The pool being bounded is also why the timeout matters. A read is
  // serviced by whichever app owns the selection and can block for as long
  // as that app likes, and a `spawn_blocking` task can't be cancelled — so
  // without a bound on the wait, enough hung reads would occupy pool threads
  // permanently and starve every other blocking task in the runtime, not
  // just the caller. Timing out doesn't reclaim the thread, but it stops the
  // caller adding more of them behind an unbounded await.
  //
  // A join error (a backend that panics mid-read) yields `None` too, rather
  // than leaving the caller's promise pending forever.
  let read =
    ende_core::unsync::spawn_blocking(move || api.read_clipboard_text());
  // Reject rather than resolve on either failure. Resolving would hand back
  // `""`, which is exactly what a genuinely empty clipboard returns, so a
  // caller could not tell "nothing was copied" from "the owning app is
  // wedged" — and `if (await navigator.clipboard.readText())` would quietly
  // take the empty branch. The spec rejects here too.
  //
  // The two failures get different messages: a panic inside the backend has
  // nothing to do with a timeout or with another application, and pointing
  // someone at their window manager for it would be an actively wrong
  // diagnosis.
  match tokio::time::timeout(CLIPBOARD_TIMEOUT, read).await {
    Ok(Ok(text)) => Ok(text),
    Ok(Err(_join)) => Err(clipboard_failed("read")),
    Err(_elapsed) => Err(clipboard_unavailable("read")),
  }
}

/// The error a clipboard op rejects with when the backend call itself failed
/// — i.e. it panicked, so the blocking task's join returned an error. Kept
/// distinct from [`clipboard_unavailable`]: nothing timed out and no other
/// application was involved.
fn clipboard_failed(op: &str) -> deno_error::JsErrorBox {
  deno_error::JsErrorBox::generic(format!("clipboard {op} failed"))
}

/// The error a clipboard op rejects with when the call didn't finish in time.
///
/// Names the unresponsive-owner case specifically: on X11/Wayland the call is
/// serviced by whichever application owns the selection, and that being stuck
/// is the one thing a user can actually act on. Only for the timeout — see
/// [`clipboard_failed`] for a backend that failed outright.
fn clipboard_unavailable(op: &str) -> deno_error::JsErrorBox {
  deno_error::JsErrorBox::generic(format!(
    "clipboard {op} did not complete within {}s - the application that owns \
     the clipboard may be unresponsive",
    CLIPBOARD_TIMEOUT.as_secs()
  ))
}

/// Write the clipboard's text off the JS thread. Blocking semantics — and the
/// reason for going through the blocking pool — as
/// `op_desktop_read_clipboard_text`.
#[op2]
async fn op_desktop_write_clipboard_text(
  state: std::rc::Rc<std::cell::RefCell<OpState>>,
  #[string] text: String,
) -> Result<(), deno_error::JsErrorBox> {
  let api = {
    let s = state.borrow();
    s.try_borrow::<Arc<dyn DesktopApi>>().cloned()
  };
  let Some(api) = api else {
    return Ok(());
  };
  let write = ende_core::unsync::spawn_blocking(move || {
    api.write_clipboard_text(&text);
  });
  // `writeText()`'s whole contract is that resolution means the write
  // happened, so discarding the timeout here would make an app report
  // "Copied!" in precisely the case the timeout exists to catch.
  match tokio::time::timeout(CLIPBOARD_TIMEOUT, write).await {
    Ok(Ok(())) => Ok(()),
    Ok(Err(_join)) => Err(clipboard_failed("write")),
    Err(_elapsed) => Err(clipboard_unavailable("write")),
  }
}

fn permission_state_to_web_string(state: PermissionState) -> &'static str {
  // Web Permissions API state values; `Notification.requestPermission`
  // additionally maps `Prompt` → `"default"` per the Notifications spec.
  match state {
    PermissionState::Granted => "granted",
    PermissionState::Denied => "denied",
    PermissionState::Prompt => "prompt",
    PermissionState::Unsupported => "unsupported",
  }
}

#[op2(fast)]
fn op_desktop_notifications_supported(state: &OpState) -> bool {
  state
    .try_borrow::<Arc<dyn DesktopApi>>()
    .is_some_and(|api| api.notifications_supported())
}

#[op2]
#[string]
async fn op_desktop_request_notification_permission(
  state: std::rc::Rc<std::cell::RefCell<OpState>>,
) -> String {
  let api = {
    let s = state.borrow();
    s.try_borrow::<Arc<dyn DesktopApi>>().cloned()
  };
  let Some(api) = api else {
    // No backend wired up (snapshot build or non-desktop runtime).
    return "unsupported".to_string();
  };
  let (tx, rx) = tokio::sync::oneshot::channel::<PermissionState>();
  api.request_notification_permission(Box::new(move |state| {
    let _ = tx.send(state);
  }));
  // If the backend forgets to invoke the callback (programmer error in a
  // hypothetical custom backend), the channel drops and `recv` returns
  // `Err` — surface that as "unsupported" so JS gets a stable result.
  permission_state_to_web_string(
    rx.await.unwrap_or(PermissionState::Unsupported),
  )
  .to_string()
}

#[op2]
#[string]
async fn op_desktop_query_notification_permission(
  state: std::rc::Rc<std::cell::RefCell<OpState>>,
) -> String {
  let api = {
    let s = state.borrow();
    s.try_borrow::<Arc<dyn DesktopApi>>().cloned()
  };
  let Some(api) = api else {
    return "unsupported".to_string();
  };
  let (tx, rx) = tokio::sync::oneshot::channel::<PermissionState>();
  api.query_notification_permission(Box::new(move |state| {
    let _ = tx.send(state);
  }));
  permission_state_to_web_string(
    rx.await.unwrap_or(PermissionState::Unsupported),
  )
  .to_string()
}

struct Dock {
  api: Arc<dyn DesktopApi>,
}

// SAFETY: we're sure this can be GCed
unsafe impl ende_core::GarbageCollected for Dock {
  fn trace(&self, _visitor: &mut ende_core::v8::cppgc::Visitor) {}

  fn get_name(&self) -> &'static std::ffi::CStr {
    c"Dock"
  }
}

impl ende_core::Resource for Dock {
  fn name(&self) -> Cow<'_, str> {
    "Dock".into()
  }
}

#[op2]
impl Dock {
  #[constructor]
  fn new(
    state: &OpState,
    scope: &mut v8::PinScope<'_, '_>,
  ) -> Result<v8::Global<v8::Value>, deno_error::JsErrorBox> {
    let api = desktop_api(state, "Dock")?;

    let dock = Dock { api };
    let dock = ende_core::cppgc::make_cppgc_object(scope, dock);
    let event_target_setup = state.borrow::<EventTargetSetup>();
    let webidl_brand = v8::Local::new(scope, event_target_setup.brand.clone());
    dock.set(scope, webidl_brand, webidl_brand);
    let set_event_target_data =
      v8::Local::new(scope, event_target_setup.set_event_target_data.clone());
    let null = v8::null(scope);
    set_event_target_data.call(scope, null.into(), &[dock.into()]);
    let dock = dock.cast::<v8::Value>();

    Ok(v8::Global::new(scope, dock))
  }

  /// `null` (or `undefined`) clears the badge, like `""`. A plain string
  /// argument would stringify it, and the dock would show "null".
  fn set_badge(&self, #[string] text: Option<String>) {
    self.api.set_dock_badge(text.as_deref().unwrap_or(""));
  }

  #[fast]
  fn bounce(&self, critical: bool) {
    self.api.bounce_dock(critical);
  }

  fn set_menu(&self, #[serde] menu: Option<Vec<MenuItem>>) {
    self.api.set_dock_menu(menu);
  }

  #[fast]
  fn set_visible(&self, visible: bool) {
    self.api.set_dock_visible(visible);
  }
}

struct Tray {
  api: Arc<dyn DesktopApi>,
  tray_id: u32,
}

// SAFETY: we're sure this can be GCed
unsafe impl ende_core::GarbageCollected for Tray {
  fn trace(&self, _visitor: &mut ende_core::v8::cppgc::Visitor) {}

  fn get_name(&self) -> &'static std::ffi::CStr {
    c"Tray"
  }
}

impl ende_core::Resource for Tray {
  fn name(&self) -> Cow<'_, str> {
    "Tray".into()
  }
}

#[op2]
impl Tray {
  #[constructor]
  fn new(
    state: &OpState,
    scope: &mut v8::PinScope<'_, '_>,
  ) -> Result<v8::Global<v8::Value>, deno_error::JsErrorBox> {
    let api = desktop_api(state, "Tray")?;

    let tray_id = api.create_tray();
    let tray = Tray { api, tray_id };
    let tray = ende_core::cppgc::make_cppgc_object(scope, tray);
    let event_target_setup = state.borrow::<EventTargetSetup>();
    let webidl_brand = v8::Local::new(scope, event_target_setup.brand.clone());
    tray.set(scope, webidl_brand, webidl_brand);
    let set_event_target_data =
      v8::Local::new(scope, event_target_setup.set_event_target_data.clone());
    let null = v8::null(scope);
    set_event_target_data.call(scope, null.into(), &[tray.into()]);
    let tray = tray.cast::<v8::Value>();

    Ok(v8::Global::new(scope, tray))
  }

  #[getter]
  fn tray_id(&self) -> u32 {
    self.tray_id
  }

  #[fast]
  fn set_icon(&self, #[buffer] png_bytes: &[u8]) {
    self.api.set_tray_icon(self.tray_id, png_bytes);
  }

  fn set_icon_dark(&self, #[buffer] png_bytes: Option<&[u8]>) {
    self.api.set_tray_icon_dark(self.tray_id, png_bytes);
  }

  fn set_tooltip(&self, #[string] text: Option<String>) {
    self.api.set_tray_tooltip(self.tray_id, text.as_deref());
  }

  fn set_menu(&self, #[serde] menu: Option<Vec<MenuItem>>) {
    self.api.set_tray_menu(self.tray_id, menu);
  }

  #[serde]
  fn get_bounds(&self) -> Option<TrayBounds> {
    self
      .api
      .get_tray_bounds(self.tray_id)
      .map(|(x, y, width, height)| TrayBounds {
        x,
        y,
        width,
        height,
      })
  }

  // DESKTOP_JS exposes the public `destroy` wrapper that also updates its tray
  // registry. Keep the native primitive on a distinct symbol-backed slot.
  #[fast]
  #[symbol("Deno_privateDesktopTrayDestroy")]
  fn destroy(&self) {
    self.api.destroy_tray(self.tray_id);
  }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct TrayBounds {
  x: i32,
  y: i32,
  width: i32,
  height: i32,
}

struct Notification {
  api: Arc<dyn DesktopApi>,
  notification_id: u32,
  title: String,
  body: String,
  icon: String,
  tag: String,
  dir: String,
  lang: String,
  badge: String,
  silent: Option<bool>,
  require_interaction: bool,
  data: v8::Global<v8::Value>,
}

// SAFETY: we're sure this can be GCed
unsafe impl ende_core::GarbageCollected for Notification {
  fn trace(&self, _visitor: &mut ende_core::v8::cppgc::Visitor) {}

  fn get_name(&self) -> &'static std::ffi::CStr {
    c"Notification"
  }
}

impl ende_core::Resource for Notification {
  fn name(&self) -> Cow<'_, str> {
    "Notification".into()
  }
}

#[derive(FromV8)]
struct NotificationConstructorOptions {
  body: Option<String>,
  icon: Option<String>,
  tag: Option<String>,
  dir: Option<String>,
  lang: Option<String>,
  badge: Option<String>,
  silent: Option<bool>,
  require_interaction: Option<bool>,
  data: Option<v8::Global<v8::Value>>,
}

#[op2]
impl Notification {
  #[constructor]
  fn new(
    state: &OpState,
    scope: &mut v8::PinScope<'_, '_>,
    #[string] title: String,
    #[scoped] options: Option<NotificationConstructorOptions>,
    #[buffer] icon_bytes: Option<&[u8]>,
  ) -> Result<v8::Global<v8::Value>, deno_error::JsErrorBox> {
    let api = desktop_api(state, "Notification")?;

    let options = options.unwrap_or(NotificationConstructorOptions {
      body: None,
      icon: None,
      tag: None,
      dir: None,
      lang: None,
      badge: None,
      silent: None,
      require_interaction: None,
      data: None,
    });

    let notification_id = api.show_notification(
      &title,
      options.body.as_deref(),
      icon_bytes,
      options.tag.as_deref(),
      options.silent,
      options.require_interaction,
    );

    let data = options.data.unwrap_or_else(|| {
      let null: v8::Local<v8::Value> = v8::null(scope).into();
      v8::Global::new(scope, null)
    });

    let notification = Notification {
      api,
      notification_id,
      title,
      body: options.body.unwrap_or_default(),
      icon: options.icon.unwrap_or_default(),
      tag: options.tag.unwrap_or_default(),
      dir: options.dir.unwrap_or_else(|| "auto".to_string()),
      lang: options.lang.unwrap_or_default(),
      badge: options.badge.unwrap_or_default(),
      silent: options.silent,
      require_interaction: options.require_interaction.unwrap_or(false),
      data,
    };
    let notification = ende_core::cppgc::make_cppgc_object(scope, notification);
    let event_target_setup = state.borrow::<EventTargetSetup>();
    let webidl_brand = v8::Local::new(scope, event_target_setup.brand.clone());
    notification.set(scope, webidl_brand, webidl_brand);
    let set_event_target_data =
      v8::Local::new(scope, event_target_setup.set_event_target_data.clone());
    let null = v8::null(scope);
    set_event_target_data.call(scope, null.into(), &[notification.into()]);
    let notification = notification.cast::<v8::Value>();

    Ok(v8::Global::new(scope, notification))
  }

  #[getter]
  fn notification_id(&self) -> u32 {
    self.notification_id
  }

  #[getter]
  #[string]
  fn title(&self) -> String {
    self.title.clone()
  }

  #[getter]
  #[string]
  fn body(&self) -> String {
    self.body.clone()
  }

  #[getter]
  #[string]
  fn icon(&self) -> String {
    self.icon.clone()
  }

  #[getter]
  #[string]
  fn tag(&self) -> String {
    self.tag.clone()
  }

  #[getter]
  #[string]
  fn dir(&self) -> String {
    self.dir.clone()
  }

  #[getter]
  #[string]
  fn lang(&self) -> String {
    self.lang.clone()
  }

  #[getter]
  #[string]
  fn badge(&self) -> String {
    self.badge.clone()
  }

  #[getter]
  fn silent<'a>(
    &self,
    scope: &mut v8::PinScope<'a, '_>,
  ) -> v8::Local<'a, v8::Value> {
    match self.silent {
      Some(b) => v8::Boolean::new(scope, b).into(),
      None => v8::null(scope).into(),
    }
  }

  #[fast]
  #[getter]
  fn require_interaction(&self) -> bool {
    self.require_interaction
  }

  #[getter]
  fn data(&self) -> v8::Global<v8::Value> {
    self.data.clone()
  }

  #[fast]
  fn close(&self) {
    if self.notification_id != 0 {
      self.api.close_notification(self.notification_id);
    }
  }
}

ende_core::extension!(
  ende_desktop,
  ops = [
    op_desktop_apply_patch,
    op_desktop_exiting_on_error,
    op_desktop_init,
    op_desktop_recv_event,
    op_desktop_resolve_bind_call,
    op_desktop_reject_bind_call,
    op_desktop_answer_close_request,
    op_desktop_alert,
    op_desktop_alert_async,
    op_desktop_confirm,
    op_desktop_prompt,
    op_desktop_read_clipboard_text,
    op_desktop_write_clipboard_text,
    op_desktop_send_error_report,
    op_desktop_request_notification_permission,
    op_desktop_query_notification_permission,
    op_desktop_notifications_supported,
  ],
  objects = [BrowserWindow, Dock, Tray, Notification],
);

#[cfg(test)]
mod tests {
  use ende_core::serde_json;
  use ende_core::serde_json::json;

  use super::BrowserWindow;
  use super::DesktopEvent;
  use super::DesktopValue;
  use super::MenuItem;
  use super::OpenDevtoolsOptions;
  use super::PendingBindResponses;
  use super::PermissionState;
  use super::Tray;
  use super::check_pdf_output;
  use super::dylib_magic_ok;
  use super::permission_state_to_web_string;
  use super::register_bind_call;
  use super::verify_ed25519_b64;
  use super::warn_deprecated_devtools_deno_option;

  // These tests pin the wire format that the DESKTOP_JS event-loop
  // IIFE consumes. Changing any of these shapes is a breaking change
  // for in-renderer event listeners — the assertions below should
  // fail if you change a field name or remove a `#[serde(rename_all =
  // "camelCase")]` so you find out at test time, not at runtime in the
  // packaged app.

  // --- auto-update confirmation ---

  #[test]
  fn update_trial_writes_the_sentinel_once() {
    let dir = test_util::TempDir::new();
    let trial = super::UpdateTrial::new(dir.path().join("app.dylib").as_path());
    let sentinel = dir.path().join("app.dylib.update-ok");
    trial.confirm();
    assert!(sentinel.exists());
    // A second confirmation (the exit hook after the post-load one) is a
    // no-op.
    sentinel.remove_file();
    trial.confirm();
    assert!(!sentinel.exists());
  }

  #[test]
  fn update_trial_is_confirmed_after_startup_unless_exiting_on_error() {
    let dir = test_util::TempDir::new();
    let dylib = dir.path().join("app.dylib");
    let sentinel = dir.path().join("app.dylib.update-ok");

    let trial = super::UpdateTrial::new(dylib.as_path());
    trial.confirm_after_startup();
    assert!(sentinel.exists());
    sentinel.remove_file();

    // An uncaught error at startup: the error exit follows, with code 1.
    let trial = super::UpdateTrial::new(dylib.as_path());
    trial.exiting_on_error();
    trial.confirm_after_startup();
    assert!(!sentinel.exists());
  }

  // --- auto-update patch staging ---

  /// Fake native libraries: ELF magic plus distinct bodies.
  fn fake_library(body: &str) -> Vec<u8> {
    let mut bytes = b"\x7fELF".to_vec();
    bytes.extend(body.repeat(64).into_bytes());
    bytes
  }

  fn make_patch(old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut patch = Vec::new();
    qbsdiff::Bsdiff::new(old, new)
      .compare(std::io::Cursor::new(&mut patch))
      .unwrap();
    patch
  }

  #[test]
  fn stage_patch_stages_the_library_the_patch_was_made_for() {
    let dir = test_util::TempDir::new();
    let (v1, v2) = (fake_library("version 1;"), fake_library("version 2;"));
    let patch = make_patch(&v1, &v2);
    let dylib = dir.path().join("app.dylib");
    dylib.write(&v1);
    let staged = super::stage_patch(
      dylib.as_path(),
      &patch,
      &super::sha256_hex(&patch),
      &super::sha256_hex(&v2),
    )
    .unwrap();
    assert_eq!(staged, dir.path().join("app.dylib.update").to_path_buf());
    assert_eq!(
      dir
        .path()
        .join("app.dylib.update")
        .read_to_bytes_if_exists()
        .unwrap(),
      v2
    );
  }

  #[test]
  fn stage_patch_rejects_a_patch_applied_to_the_wrong_library() {
    // The v1 -> v2 patch, with v2 already on disk: the running code is v1,
    // but a swapped-in v2 is what the patch would be applied to. bspatch
    // succeeds and gives neither version.
    let dir = test_util::TempDir::new();
    let (v1, v2) = (fake_library("version 1;"), fake_library("version 2;"));
    let patch = make_patch(&v1, &v2);
    let dylib = dir.path().join("app.dylib");
    dylib.write(&v2);
    let err = super::stage_patch(
      dylib.as_path(),
      &patch,
      &super::sha256_hex(&patch),
      &super::sha256_hex(&v2),
    )
    .unwrap_err();
    assert!(
      err.to_string().contains("patched library SHA-256 mismatch"),
      "{err}"
    );
    assert!(
      !dir.path().join("app.dylib.update").exists(),
      "nothing staged"
    );
  }

  #[test]
  fn stage_patch_refuses_an_update_that_was_rolled_back() {
    // v2 crashed in its trial launch and was rolled back to v1. The release
    // server still offers v1 -> v2: staging it again would crash every other
    // launch until the server changes.
    let dir = test_util::TempDir::new();
    let (v1, v2) = (fake_library("version 1;"), fake_library("version 2;"));
    let patch = make_patch(&v1, &v2);
    let dylib = dir.path().join("app.dylib");
    dylib.write(&v2);
    super::reject_update(dylib.as_path()).unwrap();
    dylib.write(&v1);
    let err = super::stage_patch(
      dylib.as_path(),
      &patch,
      &super::sha256_hex(&patch),
      &super::sha256_hex(&v2),
    )
    .unwrap_err();
    assert!(err.to_string().contains("was rolled back"), "{err}");
    assert!(
      !dir.path().join("app.dylib.update").exists(),
      "nothing staged"
    );
    // A different update still goes through.
    let v3 = fake_library("version 3;");
    let patch = make_patch(&v1, &v3);
    super::stage_patch(
      dylib.as_path(),
      &patch,
      &super::sha256_hex(&patch),
      &super::sha256_hex(&v3),
    )
    .unwrap();
  }

  #[test]
  fn stage_patch_needs_the_patched_library_hash() {
    let dir = test_util::TempDir::new();
    let (v1, v2) = (fake_library("version 1;"), fake_library("version 2;"));
    let patch = make_patch(&v1, &v2);
    let dylib = dir.path().join("app.dylib");
    dylib.write(&v1);
    let err = super::stage_patch(
      dylib.as_path(),
      &patch,
      &super::sha256_hex(&patch),
      "",
    )
    .unwrap_err();
    assert!(err.to_string().contains("patched library"), "{err}");
    assert!(
      !dir.path().join("app.dylib.update").exists(),
      "nothing staged"
    );
  }

  // --- auto-update manifest verification ---
  //
  // The patch op gets the manifest bytes and their signature, not hashes:
  // it verifies the signature with the key pinned at build and takes the
  // hashes from the verified manifest. So a script that can call
  // `Ende.autoUpdate`, or even the op, can't stage a patch of its own.

  const RELEASE_URL: &str = "https://releases.example/app";

  /// A v1 app on disk with a v1 -> v2 patch, and the release key.
  struct Release {
    dir: test_util::TempDir,
    v2: Vec<u8>,
    patch: Vec<u8>,
    key: ed25519_dalek::SigningKey,
  }

  impl Release {
    fn new() -> Self {
      let dir = test_util::TempDir::new();
      let (v1, v2) = (fake_library("version 1;"), fake_library("version 2;"));
      dir.path().join("app.dylib").write(&v1);
      let patch = make_patch(&v1, &v2);
      let (key, _) = keypair_from_seed(&[7u8; 32]);
      Self {
        dir,
        v2,
        patch,
        key,
      }
    }

    fn public_key(&self) -> [u8; 32] {
      self.key.verifying_key().to_bytes()
    }

    /// The running app's update state, with `pinned` as the key built in.
    fn state(&self, pinned: Option<[u8; 32]>) -> super::AutoUpdateState {
      super::AutoUpdateState {
        dylib_path: self.dir.path().join("app.dylib").to_path_buf(),
        app_version: Some("1.0.0".to_string()),
        rolled_back: false,
        update_trial: None,
        pinned: pinned.map(|public_key| super::PinnedRelease {
          base_url: RELEASE_URL.to_string(),
          public_key,
        }),
        bundle_hash: None,
      }
    }

    /// [`Self::manifest`] for 2.0.0, with `bundle_hash` as its patch
    /// entry's `bundleHash`.
    fn manifest_with_bundle_hash(
      &self,
      bundle_hash: ende_core::serde_json::Value,
    ) -> String {
      let mut manifest: ende_core::serde_json::Value =
        ende_core::serde_json::from_str(&self.manifest("2.0.0")).unwrap();
      manifest["patches"]["1.0.0"]["bundleHash"] = bundle_hash;
      manifest.to_string()
    }

    /// A manifest offering `version` with the v1 -> v2 patch for 1.0.0.
    fn manifest(&self, version: &str) -> String {
      self.manifest_from("1.0.0", version)
    }

    /// A manifest offering `version` with the v1 -> v2 patch for `from`.
    fn manifest_from(&self, from: &str, version: &str) -> String {
      let mut patches = ende_core::serde_json::Map::new();
      patches.insert(
        from.to_string(),
        json!({
          "name": "p.bin",
          "sha256": super::sha256_hex(&self.patch),
          "targetSha256": super::sha256_hex(&self.v2),
        }),
      );
      json!({ "version": version, "patches": patches }).to_string()
    }

    fn sign(&self, manifest: &str) -> String {
      use ed25519_dalek::Signer;
      b64(&self.key.sign(manifest.as_bytes()).to_bytes())
    }

    fn apply(
      &self,
      state: &super::AutoUpdateState,
      manifest: &str,
      signature: &str,
      public_key: &str,
    ) -> Result<Option<std::path::PathBuf>, deno_error::JsErrorBox> {
      super::verify_and_stage(
        state,
        &super::UpdateRequest {
          base_url: RELEASE_URL,
          manifest: manifest.as_bytes(),
          signature_b64: signature,
          public_key_b64: public_key,
          patch: &self.patch,
        },
      )
    }

    fn staged(&self) -> bool {
      self.dir.path().join("app.dylib.update").exists()
    }
  }

  #[test]
  fn signed_update_is_staged() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let manifest = release.manifest("2.0.0");
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap();
    assert_eq!(
      staged,
      Some(release.dir.path().join("app.dylib.update").to_path_buf())
    );
    assert_eq!(
      release
        .dir
        .path()
        .join("app.dylib.update")
        .read_to_bytes_if_exists()
        .unwrap(),
      release.v2
    );
  }

  #[test]
  fn update_signed_with_another_key_is_refused() {
    let release = Release::new();
    let (other, _) = keypair_from_seed(&[8u8; 32]);
    let state = release.state(Some(other.verifying_key().to_bytes()));
    let manifest = release.manifest("2.0.0");
    let err = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap_err();
    assert!(
      err.to_string().contains("signature verification failed"),
      "{err}"
    );
    assert!(!release.staged());
  }

  #[test]
  fn tampered_manifest_is_refused() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let signature = release.sign(&release.manifest("2.0.0"));
    let err = release
      .apply(&state, &release.manifest("3.0.0"), &signature, "")
      .unwrap_err();
    assert!(
      err.to_string().contains("signature verification failed"),
      "{err}"
    );
    assert!(!release.staged());
  }

  #[test]
  fn tampered_hashes_are_refused() {
    // Hashes for a patch of the attacker's choosing, under the signature of
    // the real manifest.
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let manifest = release.manifest("2.0.0");
    let signature = release.sign(&manifest);
    let evil = fake_library("evil;");
    let evil_patch = make_patch(&fake_library("version 1;"), &evil);
    let tampered = manifest
      .replace(
        &super::sha256_hex(&release.patch),
        &super::sha256_hex(&evil_patch),
      )
      .replace(&super::sha256_hex(&release.v2), &super::sha256_hex(&evil));
    assert_ne!(tampered, manifest);
    let err = super::verify_and_stage(
      &state,
      &super::UpdateRequest {
        base_url: RELEASE_URL,
        manifest: tampered.as_bytes(),
        signature_b64: &signature,
        public_key_b64: "",
        patch: &evil_patch,
      },
    )
    .unwrap_err();
    assert!(
      err.to_string().contains("signature verification failed"),
      "{err}"
    );
    // The signed hashes don't fit another patch either.
    let err = super::verify_and_stage(
      &state,
      &super::UpdateRequest {
        base_url: RELEASE_URL,
        manifest: manifest.as_bytes(),
        signature_b64: &signature,
        public_key_b64: "",
        patch: &evil_patch,
      },
    )
    .unwrap_err();
    assert!(err.to_string().contains("patch SHA-256 mismatch"), "{err}");
    assert!(!release.staged());
  }

  #[test]
  fn unsigned_update_is_refused_when_a_key_is_pinned() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let err = release
      .apply(&state, &release.manifest("2.0.0"), "", "")
      .unwrap_err();
    assert!(err.to_string().contains("isn't signed"), "{err}");
    assert!(!release.staged());
  }

  #[test]
  fn update_from_another_url_is_refused_when_a_key_is_pinned() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let manifest = release.manifest("2.0.0");
    let err = super::verify_and_stage(
      &state,
      &super::UpdateRequest {
        base_url: "https://evil.example/app",
        manifest: manifest.as_bytes(),
        signature_b64: &release.sign(&manifest),
        public_key_b64: "",
        patch: &release.patch,
      },
    )
    .unwrap_err();
    assert!(err.to_string().contains("pinned at build"), "{err}");
    assert!(!release.staged());
    // A trailing slash is the same URL.
    let staged = super::verify_and_stage(
      &state,
      &super::UpdateRequest {
        base_url: &format!("{RELEASE_URL}/"),
        manifest: manifest.as_bytes(),
        signature_b64: &release.sign(&manifest),
        public_key_b64: "",
        patch: &release.patch,
      },
    )
    .unwrap();
    assert!(staged.is_some());
  }

  #[test]
  fn another_runtime_key_is_refused_when_a_key_is_pinned() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let (other, _) = keypair_from_seed(&[8u8; 32]);
    let manifest = release.manifest("2.0.0");
    let err = release
      .apply(
        &state,
        &manifest,
        &release.sign(&manifest),
        &b64(&other.verifying_key().to_bytes()),
      )
      .unwrap_err();
    assert!(err.to_string().contains("pinned at build"), "{err}");
    assert!(!release.staged());
    // The pinned key itself is fine.
    let staged = release
      .apply(
        &state,
        &manifest,
        &release.sign(&manifest),
        &b64(&release.public_key()),
      )
      .unwrap();
    assert!(staged.is_some());
  }

  #[test]
  fn older_signed_update_is_refused() {
    // A replayed manifest of an older release would downgrade the app to
    // code with known bugs.
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    for version in ["0.9.0", "1.0.0-beta.1"] {
      let manifest = release.manifest(version);
      let err = release
        .apply(&state, &manifest, &release.sign(&manifest), "")
        .unwrap_err();
      assert!(err.to_string().contains("older"), "{version}: {err}");
    }
    assert!(!release.staged());
  }

  #[test]
  fn signed_update_needs_versions_it_can_order() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let manifest = release.manifest("2");
    let err = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap_err();
    assert!(err.to_string().contains("ChronVer"), "{err}");
    assert!(!release.staged());
  }

  #[test]
  fn chronver_updates_are_ordered_by_date() {
    // Ende's own versioning: YYYY.MM.DD[.N].
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.app_version = Some("2026.12.02".to_string());
    for (version, outcome) in [
      ("2026.11.30.3", Err("older")),
      ("2026.12.02", Ok(false)),
      ("2026.12.02.1", Ok(true)),
    ] {
      let manifest = release.manifest_from("2026.12.02", version);
      let result =
        release.apply(&state, &manifest, &release.sign(&manifest), "");
      match outcome {
        Ok(staged) => {
          assert_eq!(result.unwrap().is_some(), staged, "{version}")
        }
        Err(why) => {
          let err = result.unwrap_err();
          assert!(err.to_string().contains(why), "{version}: {err}");
        }
      }
    }
  }

  #[test]
  fn update_in_another_version_scheme_is_refused() {
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.app_version = Some("2026.12.02.1".to_string());
    let manifest = release.manifest_from("2026.12.02.1", "2.0.0");
    let err = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap_err();
    assert!(err.to_string().contains("ChronVer"), "{err}");
    state.app_version = Some("1.0.0".to_string());
    let manifest = release.manifest("2026.01.05");
    let err = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap_err();
    assert!(err.to_string().contains("ChronVer"), "{err}");
    assert!(!release.staged());
  }

  #[test]
  fn same_version_with_other_build_metadata_is_a_no_op() {
    // Semver orders `1.0.0+2` equal to `1.0.0`, though they aren't `==`.
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let manifest = release.manifest("1.0.0+build.2");
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap();
    assert_eq!(staged, None);
    assert!(!release.staged());
  }

  #[test]
  fn update_versions_the_updater_can_order() {
    for version in ["1.0.0", "1.0.0-beta.1", "2026.12.02", "2026.12.02.1"] {
      assert!(super::is_orderable_app_version(version), "{version}");
    }
    for version in ["1.0", "2", "2026.12", "2026.12.02.01", "latest"] {
      assert!(!super::is_orderable_app_version(version), "{version}");
    }
  }

  #[test]
  fn same_version_update_is_a_no_op() {
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    let manifest = release.manifest("1.0.0");
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap();
    assert_eq!(staged, None);
    assert!(!release.staged());
  }

  #[test]
  fn update_without_a_patch_for_this_version_is_refused() {
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.app_version = Some("1.1.0".to_string());
    let manifest = release.manifest("2.0.0");
    let err = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap_err();
    assert!(err.to_string().contains("no patch for 1.1.0"), "{err}");
    assert!(!release.staged());
  }

  // --- bundled resources and sidecars (bundleHash) ---

  fn bundle_hash_of(contents: &[u8]) -> String {
    let mut hasher = super::BundleHasher::default();
    hasher.resource("data/a.txt", contents);
    hasher.finish()
  }

  const RESOURCES_CHANGED: &str = "Auto-update: 2.0.0 changes the app's bundled resources or sidecars, which a patch can't update; reinstall the app to get 2.0.0";

  #[test]
  fn update_with_the_same_bundle_hash_is_staged() {
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.bundle_hash = Some(bundle_hash_of(b"a"));
    let manifest =
      release.manifest_with_bundle_hash(json!(bundle_hash_of(b"a")));
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap();
    assert!(staged.is_some());
  }

  #[test]
  fn update_with_another_bundle_hash_is_refused() {
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.bundle_hash = Some(bundle_hash_of(b"a"));
    for offered in [bundle_hash_of(b"b"), super::empty_bundle_hash()] {
      let manifest = release.manifest_with_bundle_hash(json!(offered));
      let err = release
        .apply(&state, &manifest, &release.sign(&manifest), "")
        .unwrap_err();
      assert_eq!(err.to_string(), RESOURCES_CHANGED);
    }
    assert!(!release.staged());
  }

  #[test]
  fn bundle_hash_is_covered_by_the_signature() {
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.bundle_hash = Some(bundle_hash_of(b"a"));
    let signed = release.manifest_with_bundle_hash(json!(bundle_hash_of(b"b")));
    let tampered = signed.replace(&bundle_hash_of(b"b"), &bundle_hash_of(b"a"));
    let err = release
      .apply(&state, &tampered, &release.sign(&signed), "")
      .unwrap_err();
    assert!(
      err.to_string().contains("signature verification failed"),
      "{err}"
    );
    assert!(!release.staged());
  }

  #[test]
  fn update_without_a_bundle_hash_is_staged_as_before() {
    // Manifests written before `bundleHash` existed.
    let release = Release::new();
    let mut state = release.state(Some(release.public_key()));
    state.bundle_hash = Some(bundle_hash_of(b"a"));
    let manifest = release.manifest("2.0.0");
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap();
    assert!(staged.is_some());
  }

  #[test]
  fn invalid_bundle_hash_is_refused() {
    let release = Release::new();
    let mut state = release.state(None);
    state.bundle_hash = Some(bundle_hash_of(b"a"));
    for offered in [json!(null), json!(1), json!("abc")] {
      let manifest = release.manifest_with_bundle_hash(offered.clone());
      let err = release.apply(&state, &manifest, "", "").unwrap_err();
      assert!(err.to_string().contains("bundleHash"), "{offered}: {err}");
    }
    assert!(!release.staged());
  }

  #[test]
  fn app_without_a_bundle_hash_takes_only_releases_without_bundled_files() {
    // An app built before bundle hashes has no resources or sidecars.
    let release = Release::new();
    let state = release.state(Some(release.public_key()));
    assert_eq!(state.bundle_hash, None);
    let manifest =
      release.manifest_with_bundle_hash(json!(bundle_hash_of(b"a")));
    let err = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap_err();
    assert_eq!(err.to_string(), RESOURCES_CHANGED);
    assert!(!release.staged());
    let manifest =
      release.manifest_with_bundle_hash(json!(super::empty_bundle_hash()));
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), "")
      .unwrap();
    assert!(staged.is_some());
  }

  #[test]
  fn bundle_hasher_keeps_fields_apart() {
    let hash = |f: &dyn Fn(&mut super::BundleHasher)| {
      let mut hasher = super::BundleHasher::default();
      f(&mut hasher);
      hasher.finish()
    };
    let hashes = [
      super::empty_bundle_hash(),
      hash(&|h| h.resource("ab", b"c")),
      hash(&|h| h.resource("a", b"bc")),
      hash(&|h| h.sidecar("tool", "tool", None, b"x")),
      hash(&|h| h.sidecar("tool", "tool", Some(b""), b"x")),
      hash(&|h| h.sidecar("tool", "tool.exe", None, b"x")),
    ];
    for (i, a) in hashes.iter().enumerate() {
      assert_eq!(a.len(), 64);
      for b in &hashes[i + 1..] {
        assert_ne!(a, b);
      }
    }
  }

  #[test]
  fn unsigned_update_is_staged_without_a_pinned_key() {
    let release = Release::new();
    let state = release.state(None);
    let staged = release
      .apply(&state, &release.manifest("2.0.0"), "", "")
      .unwrap();
    assert!(staged.is_some());
  }

  #[test]
  fn runtime_key_is_checked_in_rust_without_a_pinned_key() {
    let release = Release::new();
    let state = release.state(None);
    let manifest = release.manifest("2.0.0");
    let public_key = b64(&release.public_key());
    let err = release
      .apply(&state, &manifest, "", &public_key)
      .unwrap_err();
    assert!(err.to_string().contains("isn't signed"), "{err}");
    let err = release
      .apply(
        &state,
        &release.manifest("3.0.0"),
        &release.sign(&manifest),
        &public_key,
      )
      .unwrap_err();
    assert!(
      err.to_string().contains("signature verification failed"),
      "{err}"
    );
    assert!(!release.staged());
    let staged = release
      .apply(&state, &manifest, &release.sign(&manifest), &public_key)
      .unwrap();
    assert!(staged.is_some());
  }

  // --- printToPdf `path` permission ---

  fn pdf_state(allow_write: Option<Vec<String>>) -> ende_core::OpState {
    use ende_permissions::Permissions;
    use ende_permissions::PermissionsContainer;
    use ende_permissions::PermissionsOptions;
    use ende_permissions::RuntimePermissionDescriptorParser;

    let parser =
      RuntimePermissionDescriptorParser::new(sys_traits::impls::RealSys);
    let perms = Permissions::from_options(
      &parser,
      &PermissionsOptions {
        allow_write,
        ..Default::default()
      },
    )
    .unwrap();
    let mut state = ende_core::OpState::new(None);
    state.put(PermissionsContainer::new(
      std::sync::Arc::new(parser),
      perms,
    ));
    state.put::<ende_fs::FileSystemRc>(ende_fs::sync::new_rc(ende_fs::RealFs));
    state
  }

  #[test]
  fn print_to_pdf_without_path_needs_no_permission() {
    let state = pdf_state(None);
    assert!(check_pdf_output(&state, None).unwrap().is_none());
  }

  #[test]
  fn print_to_pdf_path_is_denied_without_write_permission() {
    let dir = test_util::TempDir::new();
    let target = dir.path().join("out.pdf");
    let state = pdf_state(None);
    let err = check_pdf_output(&state, Some(target.to_string()))
      .err()
      .unwrap();
    assert_eq!(deno_error::JsErrorClass::get_class(&err), "NotCapable");
    assert!(!target.exists());
  }

  #[tokio::test]
  async fn print_to_pdf_path_is_written_with_write_permission() {
    let dir = test_util::TempDir::new();
    let target = dir.path().join("out.pdf");
    let state = pdf_state(Some(vec![dir.path().to_string()]));
    let (fs, path) = check_pdf_output(&state, Some(target.to_string()))
      .unwrap()
      .unwrap();
    super::write_pdf(
      state.borrow::<ende_permissions::PermissionsContainer>(),
      fs,
      path,
      b"%PDF-1.4",
    )
    .await
    .unwrap();
    assert_eq!(target.read_to_string(), "%PDF-1.4");

    // The grant covers only that directory.
    let outside = test_util::TempDir::new().path().join("out.pdf");
    let err = check_pdf_output(&state, Some(outside.to_string()))
      .err()
      .unwrap();
    assert_eq!(deno_error::JsErrorClass::get_class(&err), "NotCapable");
  }

  #[test]
  fn js_wrapped_desktop_methods_use_private_symbols() {
    for (object, methods) in [
      (
        BrowserWindow::DECL,
        &["Deno_privateDesktopBind", "Deno_privateDesktopUnbind"][..],
      ),
      (Tray::DECL, &["Deno_privateDesktopTrayDestroy"][..]),
    ] {
      for name in methods {
        let method = object
          .methods
          .iter()
          .find(|method| method.name == *name)
          .unwrap_or_else(|| panic!("missing method {name}"));
        assert!(
          method.symbol_for,
          "{name} must not share a string property with its DESKTOP_JS wrapper"
        );
        let _ = method.fast_fn();
      }
    }

    for (object, public_names) in [
      (BrowserWindow::DECL, &["bind", "unbind"][..]),
      (Tray::DECL, &["destroy"][..]),
    ] {
      for name in public_names {
        assert!(
          object.methods.iter().all(|method| method.name != *name),
          "native method must not collide with the public {name} wrapper"
        );
      }
    }
  }

  #[test]
  fn open_devtools_options_ende_replaces_deprecated_deno() {
    let targets = |value| {
      serde_json::from_value::<OpenDevtoolsOptions>(value)
        .unwrap()
        .targets()
    };
    assert_eq!(targets(json!({})), (true, true));
    assert_eq!(targets(json!({ "ende": false })), (true, false));
    assert_eq!(targets(json!({ "deno": false })), (true, false));
    assert_eq!(
      targets(json!({ "renderer": false, "deno": true })),
      (false, true)
    );
    // `ende` wins over the deprecated `deno`.
    assert_eq!(
      targets(json!({ "ende": true, "deno": false })),
      (true, true)
    );
    assert_eq!(
      targets(json!({ "ende": false, "deno": true })),
      (true, false)
    );
  }

  #[test]
  fn open_devtools_deprecated_deno_option_warns_once() {
    assert!(warn_deprecated_devtools_deno_option());
    assert!(!warn_deprecated_devtools_deno_option());
  }

  #[test]
  fn menu_item_wire_shape_new_fields_are_optional() {
    // Pre-existing callers only pass label/enabled (+ optional id and
    // accelerator); checked/icon/tooltip must default rather than error.
    let item: MenuItem = serde_json::from_value(json!({
      "item": { "label": "Save", "enabled": true }
    }))
    .unwrap();
    match item {
      MenuItem::Item {
        checked,
        icon,
        tooltip,
        ..
      } => {
        assert!(!checked);
        assert!(icon.is_none());
        assert!(tooltip.is_none());
      }
      _ => panic!("expected Item"),
    }

    let item: MenuItem = serde_json::from_value(json!({
      "item": {
        "label": "Mute",
        "enabled": true,
        "checked": true,
        "icon": [0x89, 0x50, 0x4E, 0x47],
        "tooltip": "Silence notifications",
      }
    }))
    .unwrap();
    match item {
      MenuItem::Item {
        checked,
        icon,
        tooltip,
        ..
      } => {
        assert!(checked);
        assert_eq!(icon.as_deref(), Some(&[0x89u8, 0x50, 0x4E, 0x47][..]));
        assert_eq!(tooltip.as_deref(), Some("Silence notifications"));
      }
      _ => panic!("expected Item"),
    }
  }

  #[test]
  fn app_menu_click_wire_shape() {
    let v = serde_json::to_value(DesktopEvent::AppMenuClick {
      window_id: 7,
      id: "file.quit".to_string(),
    })
    .unwrap();
    assert_eq!(
      v,
      json!({
        "kind": "appMenuClick",
        "windowId": 7,
        "id": "file.quit",
      })
    );
  }

  #[test]
  fn keyboard_event_camelcases_and_keeps_type() {
    let v = serde_json::to_value(DesktopEvent::KeyboardEvent {
      window_id: 1,
      r#type: "keydown".to_string(),
      key: "a".to_string(),
      code: "KeyA".to_string(),
      shift: true,
      control: false,
      alt: false,
      meta: true,
      repeat: false,
    })
    .unwrap();
    // `type` (a Rust keyword, written `r#type`) must serialize as
    // `"type"` — the renderer reads it as `e.type` per Web spec.
    assert_eq!(v["type"], "keydown");
    assert_eq!(v["kind"], "keyboardEvent");
    assert_eq!(v["windowId"], 1);
    assert_eq!(v["shift"], true);
    assert_eq!(v["meta"], true);
  }

  #[test]
  fn mouse_click_uses_client_xy() {
    let v = serde_json::to_value(DesktopEvent::MouseClick {
      window_id: 1,
      state: "released".to_string(),
      button: 0,
      client_x: 10.5,
      client_y: 20.25,
      shift: false,
      control: false,
      alt: false,
      meta: false,
      click_count: 1,
    })
    .unwrap();
    assert_eq!(v["kind"], "mouseClick");
    // The renderer reads `e.clientX` / `e.clientY` per the Web spec.
    // Snake-case names here would silently break the JS side.
    assert_eq!(v["clientX"], 10.5);
    assert_eq!(v["clientY"], 20.25);
    assert_eq!(v["clickCount"], 1);
  }

  #[test]
  fn window_resize_wire_shape() {
    let v = serde_json::to_value(DesktopEvent::WindowResize {
      window_id: 1,
      width: 800,
      height: 600,
    })
    .unwrap();
    assert_eq!(
      v,
      json!({
        "kind": "windowResize",
        "windowId": 1,
        "width": 800,
        "height": 600,
      })
    );
  }

  #[test]
  fn dock_reopen_camelcase_payload() {
    let v = serde_json::to_value(DesktopEvent::DockReopen {
      has_visible_windows: true,
    })
    .unwrap();
    assert_eq!(v["kind"], "dockReopen");
    assert_eq!(v["hasVisibleWindows"], true);
    // The snake_case variant must NOT exist — DESKTOP_JS reads the
    // camelCased name.
    assert!(v.get("has_visible_windows").is_none());
  }

  #[test]
  fn runtime_error_omits_stack_when_none() {
    let with_stack = serde_json::to_value(DesktopEvent::RuntimeError {
      message: "boom".to_string(),
      stack: Some("at foo".to_string()),
    })
    .unwrap();
    assert_eq!(with_stack["message"], "boom");
    assert_eq!(with_stack["stack"], "at foo");

    let no_stack = serde_json::to_value(DesktopEvent::RuntimeError {
      message: "boom".to_string(),
      stack: None,
    })
    .unwrap();
    // None should serialize as JSON null (not be omitted), matching
    // what the JS handler currently expects.
    assert_eq!(no_stack["stack"], serde_json::Value::Null);
  }

  #[test]
  fn notification_variants_share_field_name() {
    // All four notification variants must use the same `notificationId`
    // key so the JS handler can route by `kind` alone.
    for ev in [
      DesktopEvent::NotificationShow {
        notification_id: 42,
      },
      DesktopEvent::NotificationClick {
        notification_id: 42,
      },
      DesktopEvent::NotificationClose {
        notification_id: 42,
      },
      DesktopEvent::NotificationError {
        notification_id: 42,
      },
    ] {
      let v = serde_json::to_value(&ev).unwrap();
      assert_eq!(v["notificationId"], 42, "for variant {ev:?}");
    }
  }

  // --- Every remaining DesktopEvent variant gets a kind pin ---

  fn kind_of(ev: DesktopEvent) -> String {
    serde_json::to_value(ev).unwrap()["kind"]
      .as_str()
      .expect("kind must be a string")
      .to_string()
  }

  #[test]
  fn every_variant_has_camelcase_kind() {
    // The kind discriminator is what DESKTOP_JS switches on. A
    // misspelled or accidentally renamed variant would make its events
    // silently no-op in the renderer. Pin every kind name.
    assert_eq!(
      kind_of(DesktopEvent::AppMenuClick {
        window_id: 0,
        id: "".into()
      }),
      "appMenuClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::ContextMenuClick {
        window_id: 0,
        id: "".into()
      }),
      "contextMenuClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::KeyboardEvent {
        window_id: 0,
        r#type: "".into(),
        key: "".into(),
        code: "".into(),
        shift: false,
        control: false,
        alt: false,
        meta: false,
        repeat: false,
      }),
      "keyboardEvent"
    );
    assert_eq!(
      kind_of(DesktopEvent::BindCall {
        window_id: 0,
        name: "".into(),
        args: vec![],
        call_id: 0,
      }),
      "bindCall"
    );
    assert_eq!(
      kind_of(DesktopEvent::MouseClick {
        window_id: 0,
        state: "".into(),
        button: 0,
        client_x: 0.0,
        client_y: 0.0,
        shift: false,
        control: false,
        alt: false,
        meta: false,
        click_count: 0,
      }),
      "mouseClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::MouseMove {
        window_id: 0,
        client_x: 0.0,
        client_y: 0.0,
        shift: false,
        control: false,
        alt: false,
        meta: false,
      }),
      "mouseMove"
    );
    assert_eq!(
      kind_of(DesktopEvent::Wheel {
        window_id: 0,
        delta_x: 0.0,
        delta_y: 0.0,
        delta_mode: 0,
        client_x: 0.0,
        client_y: 0.0,
        shift: false,
        control: false,
        alt: false,
        meta: false,
      }),
      "wheel"
    );
    assert_eq!(
      kind_of(DesktopEvent::CursorEnterLeave {
        window_id: 0,
        entered: false,
        client_x: 0.0,
        client_y: 0.0,
        shift: false,
        control: false,
        alt: false,
        meta: false,
      }),
      "cursorEnterLeave"
    );
    assert_eq!(
      kind_of(DesktopEvent::FocusChanged {
        window_id: 0,
        focused: false
      }),
      "focusChanged"
    );
    assert_eq!(
      kind_of(DesktopEvent::WindowResize {
        window_id: 0,
        width: 0,
        height: 0
      }),
      "windowResize"
    );
    assert_eq!(
      kind_of(DesktopEvent::WindowMove {
        window_id: 0,
        x: 0,
        y: 0
      }),
      "windowMove"
    );
    assert_eq!(kind_of(DesktopEvent::PageLoad { window_id: 0 }), "pageLoad");
    assert_eq!(
      kind_of(DesktopEvent::CloseRequested { window_id: 0 }),
      "closeRequested"
    );
    assert_eq!(
      kind_of(DesktopEvent::RuntimeError {
        message: "".into(),
        stack: None
      }),
      "runtimeError"
    );
    assert_eq!(
      kind_of(DesktopEvent::DockMenuClick { id: "".into() }),
      "dockMenuClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::DockReopen {
        has_visible_windows: false
      }),
      "dockReopen"
    );
    assert_eq!(kind_of(DesktopEvent::TrayClick { tray_id: 0 }), "trayClick");
    assert_eq!(
      kind_of(DesktopEvent::TrayDoubleClick { tray_id: 0 }),
      "trayDoubleClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::TrayMenuClick {
        tray_id: 0,
        id: "".into()
      }),
      "trayMenuClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::NotificationShow { notification_id: 0 }),
      "notificationShow"
    );
    assert_eq!(
      kind_of(DesktopEvent::NotificationClick { notification_id: 0 }),
      "notificationClick"
    );
    assert_eq!(
      kind_of(DesktopEvent::NotificationClose { notification_id: 0 }),
      "notificationClose"
    );
    assert_eq!(
      kind_of(DesktopEvent::NotificationError { notification_id: 0 }),
      "notificationError"
    );
  }

  // --- BindCall.args round-trip ---

  #[test]
  fn bind_call_args_passes_through_arbitrary_values() {
    // BindCall carries `Vec<DesktopValue>` as `args`. We must serialize
    // it transparently (not nested under "args.value" or with a Some()
    // wrapper) so the renderer sees exactly what was passed.
    let ev = DesktopEvent::BindCall {
      window_id: 1,
      name: "greet".into(),
      args: vec![DesktopValue::Dict(vec![
        ("name".into(), DesktopValue::String("ada".into())),
        ("n".into(), DesktopValue::Int(42)),
      ])],
      call_id: 7,
    };
    let v = serde_json::to_value(&ev).unwrap();
    assert_eq!(v["args"][0]["name"], "ada");
    assert_eq!(v["args"][0]["n"], 42);
    assert_eq!(v["callId"], 7);
    assert_eq!(v["windowId"], 1);
  }

  #[test]
  fn desktop_value_binary_serializes_as_bytes() {
    // `Binary` must reach serde as `serialize_bytes` — serde_v8 turns that
    // into a `Uint8Array` on the JS side, which is what lets bindings carry
    // binary data (denoland/deno#36498). serde_cbor-style formats would show
    // this directly; through serde_json, serialize_bytes lands as an array
    // of numbers rather than an error or an objectified map.
    let j =
      serde_json::to_value(DesktopValue::Binary(vec![1, 2, 3, 255])).unwrap();
    assert_eq!(j, json!([1, 2, 3, 255]));
  }

  #[test]
  fn desktop_value_json_roundtrip_and_binary_deserialize() {
    // Non-binary values keep plain JSON semantics in both directions.
    let v = DesktopValue::Dict(vec![
      ("ok".into(), DesktopValue::Bool(true)),
      ("n".into(), DesktopValue::Int(42)),
      ("f".into(), DesktopValue::Double(1.5)),
      (
        "list".into(),
        DesktopValue::List(vec![
          DesktopValue::Null,
          DesktopValue::String("hi".into()),
        ]),
      ),
    ]);
    let j = serde_json::to_value(&v).unwrap();
    assert_eq!(
      j,
      json!({"ok": true, "n": 42, "f": 1.5, "list": [null, "hi"]})
    );
    let back: DesktopValue = serde_json::from_value(j).unwrap();
    assert_eq!(back, v);

    // Integers outside i32 degrade to Double (laufey's Int is i32-wide).
    let big: DesktopValue =
      serde_json::from_value(json!(5_000_000_000_i64)).unwrap();
    assert_eq!(big, DesktopValue::Double(5_000_000_000.0));

    // A deserializer that produces bytes (serde_v8 for Uint8Array /
    // ArrayBuffer views) must map to Binary, not error like
    // serde_json::Value's visitor did (denoland/deno#36498).
    struct Bytes(Vec<u8>);
    impl<'de> serde::Deserializer<'de> for Bytes {
      type Error = serde_json::Error;
      fn deserialize_any<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
      ) -> Result<V::Value, Self::Error> {
        visitor.visit_byte_buf(self.0)
      }
      serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes
        byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
      }
    }
    let bin: DesktopValue =
      serde::Deserialize::deserialize(Bytes(vec![9, 8, 7])).unwrap();
    assert_eq!(bin, DesktopValue::Binary(vec![9, 8, 7]));
  }

  #[test]
  fn desktop_value_rejects_nesting_past_the_depth_limit() {
    // The visitor recurses per level, so an unbounded value — a cyclic
    // object returned from a binding handler is the realistic source —
    // would run the runtime thread out of stack. It must surface an error
    // to the caller instead.
    //
    // Built as a `Value` rather than parsed from text: serde_json's own
    // parser has a recursion limit that would fire first and mask the
    // guard under test. `from_value` applies no limit of its own.
    fn nest_lists(depth: usize) -> serde_json::Value {
      let mut v = json!(1);
      for _ in 0..depth {
        v = serde_json::Value::Array(vec![v]);
      }
      v
    }

    let err =
      serde_json::from_value::<DesktopValue>(nest_lists(super::MAX_DEPTH + 1))
        .unwrap_err();
    assert!(
      err.to_string().contains("nested deeper than"),
      "expected the depth guard to reject, got: {err}"
    );

    // Nesting within the limit still deserializes, so the guard isn't
    // simply rejecting anything structured.
    serde_json::from_value::<DesktopValue>(nest_lists(super::MAX_DEPTH))
      .expect("nesting within the limit must still deserialize");
  }

  #[test]
  fn desktop_value_depth_limit_counts_maps_too() {
    // `visit_map` carries its own guard; a value nested through objects
    // rather than arrays must be bounded the same way.
    let mut v = json!(1);
    for _ in 0..super::MAX_DEPTH + 1 {
      let mut obj = serde_json::Map::new();
      obj.insert("a".to_string(), v);
      v = serde_json::Value::Object(obj);
    }
    let err = serde_json::from_value::<DesktopValue>(v).unwrap_err();
    assert!(
      err.to_string().contains("nested deeper than"),
      "expected the depth guard to reject, got: {err}"
    );
  }

  // --- error dialog single-flight ---

  #[test]
  fn error_dialog_flag_is_single_flight_and_panic_safe() {
    use std::sync::atomic::Ordering;

    use super::ERROR_DIALOG_SHOWING;
    use super::ErrorDialogGuard;

    // One test, not two: `ERROR_DIALOG_SHOWING` is a process-global static
    // and cargo runs tests on parallel threads within one binary, so two
    // tests asserting on exact `swap` results would interleave and flake.
    // Anything else added here has to join this test rather than sit
    // alongside it.
    ERROR_DIALOG_SHOWING.store(false, Ordering::SeqCst);

    // First caller takes the slot; everyone arriving while it's held is
    // turned away rather than parking another thread in a modal dialog.
    assert!(!ERROR_DIALOG_SHOWING.swap(true, Ordering::SeqCst));
    assert!(ERROR_DIALOG_SHOWING.swap(true, Ordering::SeqCst));
    assert!(ERROR_DIALOG_SHOWING.swap(true, Ordering::SeqCst));

    // Dropping the guard frees the slot for the next error.
    {
      let _guard = ErrorDialogGuard;
    }
    assert!(
      !ERROR_DIALOG_SHOWING.load(Ordering::SeqCst),
      "the guard must clear the flag on the normal path"
    );

    // And it clears it while unwinding too. A plain `store` after the call
    // would leave the flag stuck at `true` if `DesktopApi::alert` panicked,
    // suppressing every later error dialog for the life of the process.
    ERROR_DIALOG_SHOWING.store(false, Ordering::SeqCst);
    let panicked = std::panic::catch_unwind(|| {
      let _guard = ErrorDialogGuard;
      assert!(!ERROR_DIALOG_SHOWING.swap(true, Ordering::SeqCst));
      panic!("backend blew up mid-dialog");
    });
    assert!(
      panicked.is_err(),
      "the panic must propagate, not be swallowed"
    );
    assert!(
      !ERROR_DIALOG_SHOWING.load(Ordering::SeqCst),
      "the flag must be clear again so later errors can still show a dialog"
    );

    ERROR_DIALOG_SHOWING.store(false, Ordering::SeqCst);
  }

  // --- permission_state_to_web_string ---

  #[test]
  fn permission_state_strings_match_web_api() {
    // These exact strings are surfaced to JS via `Notification.permission`
    // and `navigator.permissions.query(...).state`. The Web Permissions
    // API specifies "granted" / "denied" / "prompt" verbatim; renaming
    // any of them silently breaks feature detection in user code.
    assert_eq!(
      permission_state_to_web_string(PermissionState::Granted),
      "granted"
    );
    assert_eq!(
      permission_state_to_web_string(PermissionState::Denied),
      "denied"
    );
    assert_eq!(
      permission_state_to_web_string(PermissionState::Prompt),
      "prompt"
    );
    // "unsupported" is wef-specific (the spec has no such state); DESKTOP_JS
    // maps it to a TypeError throw from requestPermission.
    assert_eq!(
      permission_state_to_web_string(PermissionState::Unsupported),
      "unsupported"
    );
  }

  // --- dylib_magic_ok ---

  #[test]
  fn dylib_magic_accepts_native_formats() {
    // 32/64-bit Mach-O, both endians.
    assert!(dylib_magic_ok(&[0xFE, 0xED, 0xFA, 0xCE]));
    assert!(dylib_magic_ok(&[0xFE, 0xED, 0xFA, 0xCF]));
    assert!(dylib_magic_ok(&[0xCE, 0xFA, 0xED, 0xFE]));
    assert!(dylib_magic_ok(&[0xCF, 0xFA, 0xED, 0xFE]));
    // Fat Mach-O (universal binary).
    assert!(dylib_magic_ok(&[0xCA, 0xFE, 0xBA, 0xBE]));
    assert!(dylib_magic_ok(&[0xCA, 0xFE, 0xBA, 0xBF]));
    // ELF (Linux).
    assert!(dylib_magic_ok(&[0x7F, b'E', b'L', b'F']));
    // PE/COFF (Windows): starts with "MZ".
    assert!(dylib_magic_ok(b"MZ\x90\x00rest_of_pe_header"));
  }

  #[test]
  fn dylib_magic_rejects_non_binaries() {
    // Plain text — what a malformed bspatch result might decode to.
    assert!(!dylib_magic_ok(b"not a dylib"));
    // Empty / too short.
    assert!(!dylib_magic_ok(b""));
    assert!(!dylib_magic_ok(b"M"));
    assert!(!dylib_magic_ok(b"MZ"));
    assert!(!dylib_magic_ok(b"MZ\x90"));
    // Random gibberish.
    assert!(!dylib_magic_ok(&[0xDE, 0xAD, 0xBE, 0xEF]));
    // The wrapper check is the last line of defence — failure here means
    // we'd write garbage as the staged dylib.
  }

  // --- verify_ed25519_b64 ---
  //
  // The trust anchor for auto-update: the manifest is signed and
  // verified against the key built into the app before any patch hash is
  // trusted. A regression that returns true for invalid input would
  // turn the whole auto-update path into "fetch + apply arbitrary code".

  fn keypair_from_seed(
    seed: &[u8; 32],
  ) -> (ed25519_dalek::SigningKey, ed25519_dalek::VerifyingKey) {
    let sk = ed25519_dalek::SigningKey::from_bytes(seed);
    let vk = sk.verifying_key();
    (sk, vk)
  }

  fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
  }

  #[test]
  fn verify_ed25519_accepts_real_signature() {
    use ed25519_dalek::Signer;
    let (sk, vk) = keypair_from_seed(&[1u8; 32]);
    let message = b"deno desktop update v1.2.3";
    let sig = sk.sign(message);
    let ok =
      verify_ed25519_b64(&b64(&vk.to_bytes()), &b64(&sig.to_bytes()), message);
    assert!(ok, "signature over message must verify");
  }

  #[test]
  fn verify_ed25519_rejects_tampered_message() {
    use ed25519_dalek::Signer;
    let (sk, vk) = keypair_from_seed(&[1u8; 32]);
    let original = b"deno desktop update v1.2.3";
    let sig = sk.sign(original);
    // Flip a single byte of the message — a correct verifier must reject.
    let tampered = b"deno desktop update v1.2.4";
    let ok =
      verify_ed25519_b64(&b64(&vk.to_bytes()), &b64(&sig.to_bytes()), tampered);
    assert!(!ok, "tampered message must fail verification");
  }

  #[test]
  fn verify_ed25519_rejects_wrong_key() {
    use ed25519_dalek::Signer;
    let (sk_a, _) = keypair_from_seed(&[1u8; 32]);
    let (_, vk_b) = keypair_from_seed(&[2u8; 32]);
    let message = b"hi";
    let sig = sk_a.sign(message);
    let ok = verify_ed25519_b64(
      &b64(&vk_b.to_bytes()),
      &b64(&sig.to_bytes()),
      message,
    );
    assert!(!ok, "signature from key A must NOT verify under key B");
  }

  #[test]
  fn verify_ed25519_rejects_malformed_inputs() {
    let message = b"hi";
    // Empty key.
    assert!(!verify_ed25519_b64("", &b64(&[0u8; 64]), message));
    // Empty sig.
    assert!(!verify_ed25519_b64(&b64(&[0u8; 32]), "", message));
    // Wrong-length key.
    assert!(!verify_ed25519_b64(
      &b64(&[0u8; 31]),
      &b64(&[0u8; 64]),
      message
    ));
    assert!(!verify_ed25519_b64(
      &b64(&[0u8; 33]),
      &b64(&[0u8; 64]),
      message
    ));
    // Wrong-length sig.
    assert!(!verify_ed25519_b64(
      &b64(&[0u8; 32]),
      &b64(&[0u8; 63]),
      message
    ));
    assert!(!verify_ed25519_b64(
      &b64(&[0u8; 32]),
      &b64(&[0u8; 65]),
      message
    ));
    // Invalid base64.
    assert!(!verify_ed25519_b64(
      "!!! not base64 !!!",
      &b64(&[0u8; 64]),
      message
    ));
    assert!(!verify_ed25519_b64(
      &b64(&[0u8; 32]),
      "@@@ not base64 @@@",
      message
    ));
  }

  // --- register_bind_call + PendingBindResponses ---

  // The op_desktop_resolve_bind_call / op_desktop_reject_bind_call ops
  // both reduce to map.remove(&call_id).map(|tx| tx.send(...)). We
  // exercise the underlying state machine directly here — the ops
  // themselves are #[op2(fast)] wrappers and aren't callable from a
  // unit test, but the bug surface is the map manipulation, not the
  // tiny op2 wrapper.

  fn resolve(responses: &PendingBindResponses, id: u32, v: DesktopValue) {
    if let Some(tx) = responses.0.lock().unwrap().remove(&id) {
      let _ = tx.send(Ok(v));
    }
  }

  fn reject(responses: &PendingBindResponses, id: u32, e: String) {
    if let Some(tx) = responses.0.lock().unwrap().remove(&id) {
      let _ = tx.send(Err(e));
    }
  }

  #[tokio::test]
  async fn bind_call_resolve_round_trips_value() {
    let responses = PendingBindResponses::new();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id = register_bind_call(&responses, tx);
    // The runtime resolves with a DesktopValue.
    resolve(
      &responses,
      id,
      DesktopValue::Dict(vec![
        ("ok".into(), DesktopValue::Bool(true)),
        ("n".into(), DesktopValue::Int(42)),
      ]),
    );
    let v = rx.await.expect("oneshot recv").expect("Ok variant");
    assert_eq!(
      v,
      DesktopValue::Dict(vec![
        ("ok".into(), DesktopValue::Bool(true)),
        ("n".into(), DesktopValue::Int(42)),
      ])
    );
    // After resolve, the map entry is gone.
    assert!(
      responses.0.lock().unwrap().is_empty(),
      "responses map must be drained after resolve"
    );
  }

  #[tokio::test]
  async fn bind_call_reject_delivers_error_string() {
    let responses = PendingBindResponses::new();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id = register_bind_call(&responses, tx);
    reject(&responses, id, "binding threw".to_string());
    let e = rx.await.unwrap().expect_err("must be Err");
    assert_eq!(e, "binding threw");
    assert!(responses.0.lock().unwrap().is_empty());
  }

  #[test]
  fn bind_call_ids_are_unique_across_concurrent_registers() {
    // The id counter is a single AtomicU32 shared across calls.
    // Registering many at once must produce distinct ids — duplicates
    // would silently route a renderer response to the wrong pending
    // call.
    let responses = PendingBindResponses::new();
    let ids: Vec<u32> = (0..50)
      .map(|_| {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        register_bind_call(&responses, tx)
      })
      .collect();
    let mut seen: std::collections::HashSet<u32> =
      std::collections::HashSet::new();
    for id in &ids {
      assert!(seen.insert(*id), "duplicate bind call id: {id}");
    }
    // All 50 are registered in the map.
    assert_eq!(responses.0.lock().unwrap().len(), 50);
  }

  #[test]
  fn bind_call_unknown_id_resolve_is_noop() {
    let responses = PendingBindResponses::new();
    // No entry registered — resolve with a random id must not panic
    // and must not affect any state.
    resolve(&responses, 999_999, DesktopValue::Null);
    reject(&responses, 999_999, "x".to_string());
    assert!(responses.0.lock().unwrap().is_empty());
  }

  #[tokio::test]
  async fn bind_call_dropped_receiver_doesnt_panic_resolve() {
    // The renderer may give up on a bind call before the Ende side
    // resolves it (window closed). The resolve path uses `let _ = tx.send(...)`
    // explicitly because the receiver might be gone; we pin that
    // behaviour here so a future refactor doesn't reintroduce a
    // .unwrap() that would crash the runtime.
    let responses = PendingBindResponses::new();
    let (tx, rx) =
      tokio::sync::oneshot::channel::<Result<DesktopValue, String>>();
    let id = register_bind_call(&responses, tx);
    drop(rx);
    resolve(&responses, id, DesktopValue::Null);
    // If we reach this line without panicking, the test passes.
  }

  // --- Event channel: discrete events are never dropped (#36950) ---

  fn window_move(x: i32) -> DesktopEvent {
    DesktopEvent::WindowMove {
      window_id: 1,
      x,
      y: 0,
    }
  }

  #[tokio::test]
  async fn discrete_events_are_not_dropped_when_queue_is_full() {
    let (tx, rx) = super::create_desktop_event_channel();
    for x in 0..super::DESKTOP_CONTINUOUS_EVENT_LIMIT {
      assert!(tx.send(window_move(x as i32)));
    }
    // The queue is full of continuous events: the next one is dropped.
    assert!(!tx.send(window_move(-1)));

    let discrete = [
      DesktopEvent::CloseRequested { window_id: 1 },
      DesktopEvent::PageLoad { window_id: 1 },
      DesktopEvent::FocusChanged {
        window_id: 1,
        focused: true,
      },
      DesktopEvent::ContextMenuClick {
        window_id: 1,
        id: "copy".into(),
      },
      DesktopEvent::AppMenuClick {
        window_id: 1,
        id: "quit".into(),
      },
    ];
    let discrete_kinds: Vec<String> = discrete
      .into_iter()
      .map(|ev| {
        let kind = serde_json::to_value(&ev).unwrap()["kind"].to_string();
        assert!(tx.send(ev), "discrete event {kind} was dropped");
        kind
      })
      .collect();

    let mut continuous = 0;
    let mut received_kinds = Vec::new();
    for _ in 0..super::DESKTOP_CONTINUOUS_EVENT_LIMIT + discrete_kinds.len() {
      let ev = rx.recv().await.unwrap();
      if ev.is_continuous() {
        continuous += 1;
      } else {
        received_kinds
          .push(serde_json::to_value(&ev).unwrap()["kind"].to_string());
      }
    }
    assert_eq!(continuous, super::DESKTOP_CONTINUOUS_EVENT_LIMIT);
    assert_eq!(received_kinds, discrete_kinds);
  }

  #[tokio::test]
  async fn continuous_events_queue_again_once_drained() {
    let (tx, rx) = super::create_desktop_event_channel();
    for x in 0..super::DESKTOP_CONTINUOUS_EVENT_LIMIT {
      tx.send(window_move(x as i32));
    }
    assert!(!tx.send(window_move(-1)));
    rx.recv().await.unwrap();
    assert!(tx.send(window_move(-2)), "a drained slot must be reusable");
    assert!(!tx.send(window_move(-3)));
  }

  #[test]
  fn only_pointer_wheel_and_geometry_events_are_continuous() {
    assert!(window_move(0).is_continuous());
    assert!(
      DesktopEvent::WindowResize {
        window_id: 1,
        width: 1,
        height: 1,
      }
      .is_continuous()
    );
    assert!(
      DesktopEvent::MouseMove {
        window_id: 1,
        client_x: 0.0,
        client_y: 0.0,
        shift: false,
        control: false,
        alt: false,
        meta: false,
      }
      .is_continuous()
    );
    assert!(!DesktopEvent::CloseRequested { window_id: 1 }.is_continuous());
    assert!(!DesktopEvent::PageLoad { window_id: 1 }.is_continuous());
    assert!(
      !DesktopEvent::KeyboardEvent {
        window_id: 1,
        r#type: "keyup".into(),
        key: "a".into(),
        code: "KeyA".into(),
        shift: false,
        control: false,
        alt: false,
        meta: false,
        repeat: false,
      }
      .is_continuous()
    );
  }

  #[tokio::test]
  async fn send_reports_a_stopped_receiver() {
    let (tx, rx) = super::create_desktop_event_channel();
    drop(rx);
    assert!(!tx.send(DesktopEvent::CloseRequested { window_id: 1 }));
    assert!(!tx.send(window_move(0)));
  }

  #[test]
  fn verify_ed25519_trims_whitespace_on_b64_inputs() {
    use ed25519_dalek::Signer;
    let (sk, vk) = keypair_from_seed(&[1u8; 32]);
    let message = b"trim me";
    let sig = sk.sign(message);
    let pk = format!("  {}\n", b64(&vk.to_bytes()));
    let sg = format!("\t{}\n", b64(&sig.to_bytes()));
    // The op trims the base64 before decoding so manifest JSON with
    // pretty-printed whitespace (or trailing newlines from `\n` literals)
    // still verifies.
    assert!(verify_ed25519_b64(&pk, &sg, message));
  }
}
