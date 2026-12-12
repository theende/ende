// Copyright 2018-2026 the Deno authors. MIT license.

//! Desktop window management for `ende compile --desktop`.
//!
//! The ops are defined in `ende_runtime::ops::desktop` and included in the
//! V8 snapshot. This module re-exports the key types and provides the JS
//! initialization code.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use ende_core::OpState;
// Re-export from runtime so endert_desktop can use them.
pub use ende_runtime::ops::desktop::AutoUpdateState;
pub use ende_runtime::ops::desktop::DesktopApi;
pub use ende_runtime::ops::desktop::MenuItem;
pub use ende_runtime::ops::desktop::PinnedRelease;
pub use ende_runtime::ops::desktop::UpdateTrial;

/// JS code that exposes desktop APIs via `Ende.BrowserWindow` and `Ende.desktop`.
pub const DESKTOP_JS: &str = r#"
(() => {
  const internals = Ende[Ende.internal];
  const {
    BrowserWindow,
    Dock,
    Tray,
    Notification: NotificationNative,
    op_desktop_init,
    op_desktop_recv_event,
    op_desktop_resolve_bind_call,
    op_desktop_reject_bind_call,
    op_desktop_answer_close_request,
    op_desktop_alert,
    op_desktop_confirm,
    op_desktop_prompt,
    op_desktop_read_clipboard_text,
    op_desktop_write_clipboard_text,
    op_desktop_request_notification_permission,
    op_desktop_query_notification_permission,
    op_desktop_notifications_supported,
  } = internals.core.ops;
  const BrowserWindowPrototype = BrowserWindow.prototype;
  Object.setPrototypeOf(BrowserWindowPrototype, EventTarget.prototype);
  const privateDesktopBind = Symbol.for("Deno_privateDesktopBind");
  const privateDesktopUnbind = Symbol.for("Deno_privateDesktopUnbind");
  const webidl = internals.webidl;

  // `webidl.configureInterface` gives the interfaces defined here the shape
  // Web IDL has: enumerable attributes and operations, and a
  // `Symbol.toStringTag`. (Ende only.)
  class UIEvent extends Event {
    #detail = 0;
    #view = null;

    get detail() { return this.#detail; }
    get view() { return this.#view; }

    constructor(type, init = {}) {
      super(type, init);
      this.#detail = init.detail ?? 0;
      this.#view = init.view ?? null;
    }
  }
  webidl.configureInterface(UIEvent);

  class FocusEvent extends UIEvent {
    #relatedTarget = null;

    get relatedTarget() { return this.#relatedTarget; }

    constructor(type, init = {}) {
      super(type, init);
      this.#relatedTarget = init.relatedTarget ?? null;
    }
  }
  webidl.configureInterface(FocusEvent);

  class KeyboardEvent extends UIEvent {
    #key = "";
    #code = "";
    #location = 0;
    #ctrlKey = false;
    #shiftKey = false;
    #altKey = false;
    #metaKey = false;
    #repeat = false;
    #isComposing = false;

    get key() { return this.#key; }
    get code() { return this.#code; }
    get location() { return this.#location; }
    get ctrlKey() { return this.#ctrlKey; }
    get shiftKey() { return this.#shiftKey; }
    get altKey() { return this.#altKey; }
    get metaKey() { return this.#metaKey; }
    get repeat() { return this.#repeat; }
    get isComposing() { return this.#isComposing; }

    constructor(type, init = {}) {
      super(type, init);
      this.#key = init.key ?? "";
      this.#code = init.code ?? "";
      this.#location = init.location ?? 0;
      this.#ctrlKey = init.ctrlKey ?? false;
      this.#shiftKey = init.shiftKey ?? false;
      this.#altKey = init.altKey ?? false;
      this.#metaKey = init.metaKey ?? false;
      this.#repeat = init.repeat ?? false;
      this.#isComposing = init.isComposing ?? false;
    }

    getModifierState(key) {
      switch (key) {
        case "Alt": return this.#altKey;
        case "Control": return this.#ctrlKey;
        case "Meta": return this.#metaKey;
        case "Shift": return this.#shiftKey;
        default: return false;
      }
    }
  }
  webidl.configureInterface(KeyboardEvent);
  webidl.defineConstants(KeyboardEvent, {
    DOM_KEY_LOCATION_STANDARD: 0,
    DOM_KEY_LOCATION_LEFT: 1,
    DOM_KEY_LOCATION_RIGHT: 2,
    DOM_KEY_LOCATION_NUMPAD: 3,
  });

  class MouseEvent extends UIEvent {
    #button = 0;
    #clientX = 0;
    #clientY = 0;
    #ctrlKey = false;
    #shiftKey = false;
    #altKey = false;
    #metaKey = false;

    get button() { return this.#button; }
    get clientX() { return this.#clientX; }
    get clientY() { return this.#clientY; }
    get screenX() { return this.#clientX; }
    get screenY() { return this.#clientY; }
    get ctrlKey() { return this.#ctrlKey; }
    get shiftKey() { return this.#shiftKey; }
    get altKey() { return this.#altKey; }
    get metaKey() { return this.#metaKey; }

    constructor(type, init = {}) {
      super(type, init);
      this.#button = init.button ?? 0;
      this.#clientX = init.clientX ?? 0;
      this.#clientY = init.clientY ?? 0;
      this.#ctrlKey = init.ctrlKey ?? false;
      this.#shiftKey = init.shiftKey ?? false;
      this.#altKey = init.altKey ?? false;
      this.#metaKey = init.metaKey ?? false;
    }

    getModifierState(key) {
      switch (key) {
        case "Alt": return this.#altKey;
        case "Control": return this.#ctrlKey;
        case "Meta": return this.#metaKey;
        case "Shift": return this.#shiftKey;
        default: return false;
      }
    }
  }
  webidl.configureInterface(MouseEvent);

  class WheelEvent extends MouseEvent {
    #deltaX = 0;
    #deltaY = 0;
    #deltaZ = 0;
    #deltaMode = 0;

    get deltaX() { return this.#deltaX; }
    get deltaY() { return this.#deltaY; }
    get deltaZ() { return this.#deltaZ; }
    get deltaMode() { return this.#deltaMode; }

    constructor(type, init = {}) {
      super(type, init);
      this.#deltaX = init.deltaX ?? 0;
      this.#deltaY = init.deltaY ?? 0;
      this.#deltaZ = init.deltaZ ?? 0;
      this.#deltaMode = init.deltaMode ?? 0;
    }
  }
  webidl.configureInterface(WheelEvent);
  webidl.defineConstants(WheelEvent, {
    DOM_DELTA_PIXEL: 0,
    DOM_DELTA_LINE: 1,
    DOM_DELTA_PAGE: 2,
  });

  op_desktop_init(
    internals.webidlBrand,
    internals.setEventTargetData,
  );

  // The constructors below wrap a native one, which constructs the instances,
  // so each wrapper takes over the native prototype: then an instance is an
  // instance of the wrapper, and its `constructor` is the wrapper.
  function adoptPrototype(wrapper, native) {
    Object.defineProperty(wrapper, "prototype", { value: native.prototype });
    Object.defineProperty(native.prototype, "constructor", {
      value: wrapper,
      writable: true,
      enumerable: false,
      configurable: true,
    });
  }

  // Window registry: windowId -> BrowserWindow instance.
  const windows = new Map();
  const nativeConstructor = BrowserWindow;
  const OrigBW = function(...args) {
    const instance = new nativeConstructor(...args);
    const windowId = instance.windowId;
    windows.set(windowId, instance);
    return instance;
  };
  Object.setPrototypeOf(OrigBW, nativeConstructor);
  adoptPrototype(OrigBW, nativeConstructor);
  Ende.BrowserWindow = OrigBW;

  internals.defineEventHandler(BrowserWindowPrototype, "keydown");
  internals.defineEventHandler(BrowserWindowPrototype, "keyup");
  internals.defineEventHandler(BrowserWindowPrototype, "mousedown");
  internals.defineEventHandler(BrowserWindowPrototype, "mouseup");
  internals.defineEventHandler(BrowserWindowPrototype, "click");
  internals.defineEventHandler(BrowserWindowPrototype, "dblclick");
  internals.defineEventHandler(BrowserWindowPrototype, "mousemove");
  internals.defineEventHandler(BrowserWindowPrototype, "wheel");
  internals.defineEventHandler(BrowserWindowPrototype, "mouseenter");
  internals.defineEventHandler(BrowserWindowPrototype, "mouseleave");
  internals.defineEventHandler(BrowserWindowPrototype, "focus");
  internals.defineEventHandler(BrowserWindowPrototype, "blur");
  internals.defineEventHandler(BrowserWindowPrototype, "resize");
  internals.defineEventHandler(BrowserWindowPrototype, "move");
  internals.defineEventHandler(BrowserWindowPrototype, "load");
  internals.defineEventHandler(BrowserWindowPrototype, "close");
  internals.defineEventHandler(BrowserWindowPrototype, "menuclick");
  internals.defineEventHandler(BrowserWindowPrototype, "contextmenuclick");

  // Per-window bind callback registry: windowId -> Map<name, fn>
  const windowBindCallbacks = new Map();

  // Binding-call correlation: when --inspect is active, both the Ende
  // and renderer consoles emit matching console.debug messages so the
  // developer can trace a binding call across isolates.
  // bindingTrace is only useful under --inspect (where ENDE_DESKTOP_MUX_WS
  // is set by the parent). `Ende.env.get` THROWS `NotCapable` if the
  // runtime wasn't compiled with --allow-env, which aborts DESKTOP_JS
  // execution before the event-loop IIFE below has a chance to register.
  // That's the "nothing works — no mouse, no keyboard, no alerts"
  // failure mode: events fire on the wef side and pile up in the mpsc
  // channel, but the JS side never reads them because this throw kills
  // the script. Catch the env-permission error and disable tracing.
  let bindingTrace = false;
  try {
    bindingTrace = typeof Ende.env?.get === "function"
      && Ende.env.get("ENDE_DESKTOP_MUX_WS") != null;
  } catch (_) {
    // No env access — fine, we just don't trace binding calls.
  }

  BrowserWindowPrototype.bind = function(name, fn) {
    const windowId = this.windowId;
    if (!windowBindCallbacks.has(windowId)) {
      windowBindCallbacks.set(windowId, new Map());
    }
    windowBindCallbacks.get(windowId).set(name, fn.bind(this));
    BrowserWindowPrototype[privateDesktopBind].call(this, name);

    // Inject a renderer-side wrapper that emits console.debug around
    // every binding call. The wrapper waits for the native binding to
    // appear (CEF registers it asynchronously via IPC) and then
    // replaces it with a logging shim.
    if (bindingTrace) {
      const escapedName = JSON.stringify(name);
      // Cap retries at ~2s (200 × 10ms). CEF registers bindings via async
      // IPC; missing them after that long means navigation tore down the
      // page or the binding will never appear, and an unbounded
      // setTimeout loop would otherwise leak forever per such call.
      this.executeJs(`(function() {
        var n = ${escapedName};
        var seq = 0;
        var attempts = 0;
        function tryWrap() {
          if (typeof window.bindings === "undefined" || typeof window.bindings[n] !== "function") {
            if (++attempts >= 200) return;
            setTimeout(tryWrap, 10);
            return;
          }
          var orig = window.bindings[n];
          if (orig.__bindTrace) return;
          window.bindings[n] = async function() {
            var id = ++seq;
            var args = Array.prototype.slice.call(arguments);
            console.debug("[binding:call]", n, ":" + id, args);
            try {
              var result = await orig.apply(this, arguments);
              console.debug("[binding:return]", n, ":" + id, result);
              return result;
            } catch (e) {
              console.debug("[binding:error]", n, ":" + id, e);
              throw e;
            }
          };
          window.bindings[n].__bindTrace = true;
        }
        tryWrap();
      })();`);
    }
  };

  BrowserWindowPrototype.unbind = function(name) {
    const windowId = this.windowId;
    const callbacks = windowBindCallbacks.get(windowId);
    if (callbacks) callbacks.delete(name);
    BrowserWindowPrototype[privateDesktopUnbind].call(this, name);
  };

  // Like any Web IDL operation of the global object, these use the global
  // object for a nullish receiver and reject any other, as the main runtime's
  // versions do.
  function assertGlobalReceiver(receiver) {
    if (receiver !== undefined && receiver !== null && receiver !== globalThis) {
      throw new TypeError("Illegal invocation");
    }
  }

  // Window operations: method syntax, so they aren't constructors. This
  // script isn't strict, so `this` is the global object for a nullish
  // receiver and an object for a primitive one.
  const { alert, confirm, prompt } = {
    alert(message = "Alert") {
      assertGlobalReceiver(this);
      op_desktop_alert("", String(message));
    },

    confirm(message = "Confirm") {
      assertGlobalReceiver(this);
      return op_desktop_confirm(String(message));
    },

    prompt(message = "Prompt", defaultValue) {
      assertGlobalReceiver(this);
      return op_desktop_prompt(String(message), defaultValue != null ? String(defaultValue) : null);
    },
  };

  Object.defineProperties(globalThis, {
    alert: internals.core.propWritable(alert),
    confirm: internals.core.propWritable(confirm),
    prompt: internals.core.propWritable(prompt),
    UIEvent: internals.core.propNonEnumerable(UIEvent),
    FocusEvent: internals.core.propNonEnumerable(FocusEvent),
    KeyboardEvent: internals.core.propNonEnumerable(KeyboardEvent),
    MouseEvent: internals.core.propNonEnumerable(MouseEvent),
    WheelEvent: internals.core.propNonEnumerable(WheelEvent),
  });

  const DockPrototype = Dock.prototype;
  Object.setPrototypeOf(DockPrototype, EventTarget.prototype);

  const docks = new Set();
  const nativeDockConstructor = Dock;
  const OrigDock = function(...args) {
    const instance = new nativeDockConstructor(...args);
    docks.add(instance);
    return instance;
  };
  Object.setPrototypeOf(OrigDock, nativeDockConstructor);
  adoptPrototype(OrigDock, nativeDockConstructor);
  Ende.Dock = OrigDock;

  internals.defineEventHandler(DockPrototype, "menuclick");
  internals.defineEventHandler(DockPrototype, "reopen");

  const dock = new OrigDock();
  Object.defineProperty(Ende, "dock", internals.core.propReadOnly(dock));

  const TrayPrototype = Tray.prototype;
  Object.setPrototypeOf(TrayPrototype, EventTarget.prototype);
  const privateDesktopTrayDestroy = Symbol.for(
    "Deno_privateDesktopTrayDestroy",
  );

  const trays = new Map();
  const nativeTrayConstructor = Tray;
  const OrigTray = function(...args) {
    const instance = new nativeTrayConstructor(...args);
    trays.set(instance.trayId, instance);
    return instance;
  };
  Object.setPrototypeOf(OrigTray, nativeTrayConstructor);
  adoptPrototype(OrigTray, nativeTrayConstructor);
  Ende.Tray = OrigTray;

  TrayPrototype.destroy = function() {
    trays.delete(this.trayId);
    TrayPrototype[privateDesktopTrayDestroy].call(this);
  };
  TrayPrototype[Symbol.dispose] = function() {
    this.destroy();
  };

  internals.defineEventHandler(TrayPrototype, "click");
  internals.defineEventHandler(TrayPrototype, "dblclick");
  internals.defineEventHandler(TrayPrototype, "menuclick");

  // High-level convenience: wire a frameless, non-activating popover window
  // to this tray icon (the classic menu-bar-app pattern). Built entirely on
  // the primitives — `new BrowserWindow({ frameless, noActivate })`,
  // `tray.getBounds()`, the tray "click" event and the window "blur" event.
  TrayPrototype.attachPanel = function(options) {
    if (typeof options === "string") options = { url: options };
    options = options ?? {};
    const width = options.width ?? 360;
    const height = options.height ?? 480;
    const hideOnBlur = options.hideOnBlur ?? true;
    const positionFn = options.position;
    const tray = this;

    const window = new Ende.BrowserWindow({
      width,
      height,
      frameless: true,
      noActivate: true,
      resizable: false,
    });
    window.hide();
    if (options.url != null) window.navigate(options.url);

    let visible = false;
    // Guards the click -> blur -> click toggle race: a tray click on a
    // focused panel blurs it (hiding via the blur handler) *before* the
    // tray "click" fires, which would otherwise immediately re-show it.
    let suppressNextShow = false;

    const place = () => {
      const bounds = tray.getBounds();
      // No bounds (e.g. Linux, where the tray protocol has no geometry):
      // leave the window at its current position.
      if (!bounds) return;
      const pos = positionFn
        ? positionFn(bounds, { width, height })
        : {
          x: Math.round(bounds.x + bounds.width / 2 - width / 2),
          y: Math.round(bounds.y + bounds.height),
        };
      window.setPosition(pos.x, pos.y);
    };

    const show = () => {
      place();
      window.show();
      // Take key focus so the panel is interactive and so losing focus
      // (clicking elsewhere) dismisses it via the blur handler.
      window.focus();
      visible = true;
    };
    const hide = () => {
      window.hide();
      visible = false;
    };
    const toggle = () => {
      if (visible) hide();
      else show();
    };

    const onTrayClick = () => {
      if (suppressNextShow) {
        suppressNextShow = false;
        return;
      }
      toggle();
    };
    tray.addEventListener("click", onTrayClick);

    let onBlur = null;
    if (hideOnBlur) {
      onBlur = () => {
        if (!visible) return;
        hide();
        // If this blur was caused by clicking the tray icon, the tray
        // "click" is about to fire — tell it to stay hidden.
        suppressNextShow = true;
        setTimeout(() => {
          suppressNextShow = false;
        }, 250);
      };
      window.addEventListener("blur", onBlur);
    }

    return {
      window,
      get visible() {
        return visible;
      },
      show,
      hide,
      toggle,
      destroy() {
        tray.removeEventListener("click", onTrayClick);
        if (onBlur) window.removeEventListener("blur", onBlur);
        window.close();
      },
    };
  };

  // --- Web Notifications API ---
  //
  // Backend wants raw PNG bytes for the icon while the Web Notifications
  // API specifies icon as a URL string. We synchronously decode `data:`
  // URLs (the only form a sync constructor can resolve without I/O) and
  // ignore other schemes — the URL is still stored verbatim on the
  // instance so `notification.icon` round-trips per spec.
  function decodeDataUrlSync(url) {
    if (typeof url !== "string" || !url.startsWith("data:")) return null;
    const comma = url.indexOf(",");
    if (comma === -1) return null;
    const meta = url.slice(5, comma);
    const isBase64 = meta.endsWith(";base64");
    const payload = url.slice(comma + 1);
    try {
      if (isBase64) {
        const bin = atob(payload);
        const out = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
        return out;
      }
      return new TextEncoder().encode(decodeURIComponent(payload));
    } catch {
      return null;
    }
  }

  const NotificationPrototype = NotificationNative.prototype;
  Object.setPrototypeOf(NotificationPrototype, EventTarget.prototype);

  const notifications = new Map();
  // The Web Notifications API constructor is `new Notification(title, options?)`
  // and shows the notification immediately. The native constructor takes
  // a third arg for pre-decoded icon bytes so the icon URL → bytes step
  // happens on the JS side (sync data: URL decoding only).
  const Notification = function Notification(title, options = undefined) {
    if (new.target === undefined) {
      throw new TypeError(
        "Class constructor Notification cannot be invoked without 'new'",
      );
    }
    if (arguments.length < 1) {
      throw new TypeError(
        "Failed to construct 'Notification': 1 argument required, but only 0 present.",
      );
    }
    const t = String(title);
    const opts = options ?? {};
    const iconBytes = decodeDataUrlSync(opts.icon);
    const instance = new NotificationNative(t, opts, iconBytes ?? undefined);
    if (instance.notificationId !== 0) {
      notifications.set(instance.notificationId, instance);
    } else {
      // The backend didn't show it (no support on this backend, or it
      // failed), so there's no id to route an event by. Fire `error` on the
      // instance as a task, so listeners added after the constructor see it.
      setTimeout(() => instance.dispatchEvent(new Event("error")), 0);
    }
    return instance;
  };
  // Notification.prototype is the native prototype, which holds the
  // attributes and `close`, as Web IDL has them; it isn't writable, and the
  // interface object inherits from EventTarget. (Ende only.)
  Object.setPrototypeOf(Notification, EventTarget);
  adoptPrototype(Notification, NotificationNative);
  Object.defineProperty(Notification, "prototype", { writable: false });
  Object.defineProperty(NotificationPrototype, Symbol.toStringTag, {
    value: "Notification",
    writable: false,
    enumerable: false,
    configurable: true,
  });

  // Cache of the last status the OS reported. `Notification.permission`
  // is a *synchronous* getter per spec, but the underlying laufey call is
  // async (it's serviced on the UI thread). The cache starts at
  // "default" and updates as `requestPermission()` / permissions.query()
  // resolve. We deliberately do NOT do a startup query — that op
  // dispatches into the laufey backend's UI thread, which may not be
  // pumping when DESKTOP_JS first runs; a hung promise there shouldn't
  // be possible to interfere with the event loop below, but the cost
  // of being defensive is also zero (apps generally read `.permission`
  // only after a user-driven request anyway).
  //
  // Web spec maps laufey's "prompt" status (no decision yet) to "default"
  // for `Notification`, and "prompt" for `navigator.permissions`. The
  // laufey "unsupported" status — emitted when the backend or platform
  // has no permission model — surfaces to JS as a thrown error from
  // requestPermission (most honest) and as "denied" from
  // permissions.query (spec doesn't have an "unsupported" state).
  let cachedNotificationPermission = op_desktop_notifications_supported()
    ? "default"
    : "denied";

  function laufeyToNotificationPermission(s) {
    // "prompt" → "default" per the Notifications spec; "unsupported"
    // is handled by the caller (throws on requestPermission).
    switch (s) {
      case "granted": return "granted";
      case "denied": return "denied";
      case "prompt": return "default";
      default: return "default";
    }
  }

  // Wrap every new descriptor mutation in a try/catch. Anything that
  // throws here would otherwise abort DESKTOP_JS execution and prevent
  // the event-loop IIFE at the bottom of this script from registering,
  // which manifests as "nothing works" (no mouse, no keyboard, no
  // alerts). The catch is logged via console.error so a regression is
  // visible but doesn't take the whole desktop runtime down with it.
  try {
    // (Ende only.) The static members as Web IDL has them: getters named
    // "get <name>" and an operation that isn't a constructor, all enumerable.
    Object.defineProperties(Notification, Object.getOwnPropertyDescriptors({
      get permission() { return cachedNotificationPermission; },
      get maxActions() { return 0; },
      requestPermission(cb = undefined) {
        // The Web Notifications spec gates `requestPermission` on a
        // transient user activation. The desktop runtime can't observe
        // renderer activations cleanly (the OS-level UN dialog lives
        // outside Chromium's activation tracking), so we don't enforce.
        const promise = (async () => {
          const s = await op_desktop_request_notification_permission();
          if (s === "unsupported") {
            // Honest signaling: this OS / backend has no notification
            // permission model. Throw rather than silently returning a
            // misleading "denied" or "granted".
            throw new TypeError(
              "Notification.requestPermission: not supported by this platform/backend",
            );
          }
          const perm = laufeyToNotificationPermission(s);
          cachedNotificationPermission = perm;
          return perm;
        })();
        if (typeof cb === "function") {
          // Deprecated callback form. Per spec, the callback is invoked
          // with the resolved permission *and* the promise still resolves.
          promise.then(
            (perm) => { try { cb(perm); } catch (_) {} },
            () => { try { cb("denied"); } catch (_) {} },
          );
        }
        return promise;
      },
    }));
  } catch (e) {
    console.error("[ende desktop] failed to install Notification permission API:", e);
  }

  internals.defineEventHandler(NotificationPrototype, "show");
  internals.defineEventHandler(NotificationPrototype, "click");
  internals.defineEventHandler(NotificationPrototype, "close");
  internals.defineEventHandler(NotificationPrototype, "error");

  Object.defineProperty(globalThis, "Notification", {
    value: Notification,
    writable: true,
    enumerable: false,
    configurable: true,
  });

  // --- navigator.permissions.query (minimal) ---
  //
  // Spec surface: `navigator.permissions.query({name})` returns a
  // Promise<PermissionStatus> where `PermissionStatus` extends EventTarget
  // and exposes a readonly `state` plus an `onchange` slot. The desktop
  // runtime today only routes `notifications` through laufey; other names
  // resolve to "denied" (Chrome's behavior for unknown / unsupported
  // names — closer to honest than "prompt" for things we can't fulfill).
  //
  // Note: we don't fire `change` events. laufey has no change-notification
  // channel for permissions, and the cached decision only flips when the
  // user goes through System Settings (rare, manual, not worth polling).
  //
  // Neither PermissionStatus nor Permissions has a constructor in Web IDL, so
  // only this script can construct a PermissionStatus, with the key.
  const illegalConstructorKey = Symbol("illegalConstructorKey");
  class PermissionStatus extends EventTarget {
    #name;
    #state;
    #onchange = null;
    constructor(key = undefined, name = undefined, state = undefined) {
      if (key !== illegalConstructorKey) webidl.illegalConstructor();
      super();
      this.#name = name;
      this.#state = state;
    }
    get name() { return this.#name; }
    get state() { return this.#state; }
    get status() { return this.#state; } // legacy alias kept by some libs
    get onchange() { return this.#onchange; }
    set onchange(v) { this.#onchange = typeof v === "function" ? v : null; }
  }
  webidl.configureInterface(PermissionStatus);

  function laufeyToPermissionsApiState(s) {
    // Spec maps "prompt" through verbatim; "unsupported" has no spec
    // analog so we return "denied" — query() shouldn't throw, but we
    // shouldn't lie and say "granted" either.
    switch (s) {
      case "granted": return "granted";
      case "denied": return "denied";
      case "prompt": return "prompt";
      default: return "denied";
    }
  }

  class Permissions {
    constructor() {
      webidl.illegalConstructor();
    }

    async query(descriptor) {
      webidl.assertBranded(this, PermissionsPrototype);
      if (descriptor == null || typeof descriptor !== "object") {
        throw new TypeError(
          "Failed to execute 'query' on 'Permissions': descriptor required",
        );
      }
      const name = String(descriptor.name);
      if (name === "notifications") {
        // No side effects per spec — never call request_*.
        const s = await op_desktop_query_notification_permission();
        // Keep Notification.permission's cache in sync: a permissions.query
        // result is authoritative and lets the synchronous getter report
        // a current value without us needing a second roundtrip.
        if (s !== "unsupported") {
          cachedNotificationPermission = laufeyToNotificationPermission(s);
        }
        return new PermissionStatus(
          illegalConstructorKey,
          name,
          laufeyToPermissionsApiState(s),
        );
      }
      // Unknown / unrouted name. Chrome returns "denied" for descriptors
      // it doesn't recognize; mimic that rather than throwing.
      return new PermissionStatus(illegalConstructorKey, name, "denied");
    }
  }
  webidl.configureInterface(Permissions);
  const PermissionsPrototype = Permissions.prototype;

  // Plug into globalThis.navigator. The base Ende runtime defines
  // `navigator` without a `permissions` slot — add ours, but don't
  // clobber the object if it's missing entirely (defensive against
  // future-Ende changes). Wrapped: a failure here must not abort the
  // event-loop IIFE below, because that's what drives all input.
  try {
    const permissions = webidl.createBranded(Permissions);
    if (typeof navigator === "object" && navigator != null) {
      // A prototype getter, as in browsers, asserting the receiver is a real
      // Navigator. (Ende only.) Named "get permissions", like Web IDL
      // attribute getters.
      const NavigatorPrototype = Object.getPrototypeOf(navigator);
      Object.defineProperty(NavigatorPrototype, "permissions", {
        ...Object.getOwnPropertyDescriptor({
          get permissions() {
            webidl.assertBranded(this, NavigatorPrototype);
            return permissions;
          },
        }, "permissions"),
        enumerable: true,
        configurable: true,
      });
    }
    Object.defineProperties(globalThis, {
      Permissions: internals.core.propNonEnumerable(Permissions),
      PermissionStatus: internals.core.propNonEnumerable(PermissionStatus),
    });
  } catch (e) {
    console.error("[ende desktop] failed to install navigator.permissions:", e);
  }

  // --- navigator.clipboard (text only) ---
  //
  // Spec surface: `navigator.clipboard` is a `Clipboard` (extends EventTarget)
  // exposing async `readText()` / `writeText()`. The ops behind them are
  // genuinely async: laufey's clipboard calls block their calling thread, and
  // on X11/Wayland a read is serviced by whichever app owns the selection, so
  // an unresponsive owner would otherwise freeze the whole runtime behind a
  // Promise that looks like it couldn't. They reject rather than resolve if
  // that owner never answers — `""` is indistinguishable from an empty
  // clipboard, and a resolved `writeText()` has to mean the write happened.
  //
  // The richer `read()` / `write()` (`ClipboardItem` / arbitrary MIME types)
  // aren't backed by laufey, so they're omitted rather than stubbed. Per spec
  // the read/write are gated on the `clipboard-read` / `clipboard-write`
  // permissions, but laufey has no clipboard permission model, so access
  // isn't gated here (mirroring how the desktop Notification surface
  // degrades).
  class Clipboard extends EventTarget {
    constructor() {
      super();
      webidl.illegalConstructor();
    }

    async readText() {
      webidl.assertBranded(this, ClipboardPrototype);
      return (await op_desktop_read_clipboard_text()) ?? "";
    }

    async writeText(data) {
      webidl.assertBranded(this, ClipboardPrototype);
      const prefix = "Failed to execute 'writeText' on 'Clipboard'";
      webidl.requiredArguments(arguments.length, 1, prefix);
      data = webidl.converters["DOMString"](data, prefix, "Argument 1");
      await op_desktop_write_clipboard_text(data);
    }
  }
  webidl.configureInterface(Clipboard);
  const ClipboardPrototype = Clipboard.prototype;

  try {
    const clipboard = webidl.createBranded(Clipboard);
    // createBranded skips the constructor, so initialize the EventTarget
    // internal slots explicitly (see ext/web/02_event.js setEventTargetData).
    internals.setEventTargetData(clipboard);

    if (typeof navigator === "object" && navigator != null) {
      // Install as a prototype getter (as in browsers) rather than an own
      // data property, asserting the receiver is a real Navigator.
      const NavigatorPrototype = Object.getPrototypeOf(navigator);
      // (Ende only.) Named "get clipboard", like Web IDL attribute getters.
      Object.defineProperty(NavigatorPrototype, "clipboard", {
        ...Object.getOwnPropertyDescriptor({
          get clipboard() {
            webidl.assertBranded(this, NavigatorPrototype);
            return clipboard;
          },
        }, "clipboard"),
        enumerable: true,
        configurable: true,
      });
    }
    Object.defineProperty(globalThis, "Clipboard", {
      value: Clipboard,
      writable: true,
      enumerable: false,
      configurable: true,
    });
  } catch (e) {
    console.error("[ende desktop] failed to install navigator.clipboard:", e);
  }

  // Start polling loops immediately. Use core.unrefOpPromise so these
  // pending ops don't block event loop completion (e.g. the pre-module
  // tick used by HMR, or module evaluation with top-level await).
  const { unrefOpPromise } = internals.core;

  // Single polling loop for all native desktop events.
  (async () => {
    while (true) {
      try {
        const p = op_desktop_recv_event();
        unrefOpPromise(p);
        const ev = await p;
        if (ev == null) break;
        switch (ev.kind) {
          case "appMenuClick": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new CustomEvent("menuclick", { detail: { id: ev.id } }));
            break;
          }
          case "contextMenuClick": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new CustomEvent("contextmenuclick", { detail: { id: ev.id } }));
            break;
          }
          case "keyboardEvent": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new KeyboardEvent(ev.type, {
              key: ev.key,
              code: ev.code,
              shiftKey: ev.shift,
              ctrlKey: ev.control,
              altKey: ev.alt,
              metaKey: ev.meta,
              repeat: ev.repeat,
            }));
            break;
          }
          case "bindCall": {
            const callbacks = windowBindCallbacks.get(ev.windowId);
            const fn_ = callbacks?.get(ev.name);
            if (!fn_) {
              op_desktop_reject_bind_call(ev.callId, "No callback bound for: " + ev.name);
              break;
            }
            // Run async so it doesn't block the event loop
            (async () => {
              try {
                const args = Array.isArray(ev.args) ? ev.args : [];
                if (bindingTrace) {
                  console.debug("[binding:call]", ev.name, ":" + ev.callId, args);
                }
                const result = await fn_(...args);
                if (bindingTrace) {
                  console.debug("[binding:return]", ev.name, ":" + ev.callId, result);
                }
                op_desktop_resolve_bind_call(ev.callId, result ?? null);
              } catch (e) {
                if (bindingTrace) {
                  console.debug("[binding:error]", ev.name, ":" + ev.callId, String(e));
                }
                op_desktop_reject_bind_call(ev.callId, String(e));
              }
            })();
            break;
          }
          case "mouseClick": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            const init = {
              button: ev.button,
              clientX: ev.clientX,
              clientY: ev.clientY,
              ctrlKey: ev.control,
              shiftKey: ev.shift,
              altKey: ev.alt,
              metaKey: ev.meta,
              detail: ev.clickCount,
            };
            if (ev.state === "pressed") {
              target.dispatchEvent(new MouseEvent("mousedown", init));
            } else {
              target.dispatchEvent(new MouseEvent("mouseup", init));
              if (ev.button === 0) {
                target.dispatchEvent(new MouseEvent("click", init));
                if (ev.clickCount >= 2) {
                  target.dispatchEvent(new MouseEvent("dblclick", init));
                }
              }
            }
            break;
          }
          case "mouseMove": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new MouseEvent("mousemove", {
              clientX: ev.clientX,
              clientY: ev.clientY,
              ctrlKey: ev.control,
              shiftKey: ev.shift,
              altKey: ev.alt,
              metaKey: ev.meta,
            }));
            break;
          }
          case "wheel": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new WheelEvent("wheel", {
              deltaX: ev.deltaX,
              deltaY: ev.deltaY,
              deltaMode: ev.deltaMode,
              clientX: ev.clientX,
              clientY: ev.clientY,
              ctrlKey: ev.control,
              shiftKey: ev.shift,
              altKey: ev.alt,
              metaKey: ev.meta,
            }));
            break;
          }
          case "cursorEnterLeave": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            const init = {
              clientX: ev.clientX,
              clientY: ev.clientY,
              ctrlKey: ev.control,
              shiftKey: ev.shift,
              altKey: ev.alt,
              metaKey: ev.meta,
            };
            target.dispatchEvent(new MouseEvent(
              ev.entered ? "mouseenter" : "mouseleave", init));
            break;
          }
          case "focusChanged": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new FocusEvent(ev.focused ? "focus" : "blur"));
            break;
          }
          case "windowResize": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new CustomEvent("resize", {
              detail: { width: ev.width, height: ev.height },
            }));
            break;
          }
          case "windowMove": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new CustomEvent("move", {
              detail: { x: ev.x, y: ev.y },
            }));
            break;
          }
          case "pageLoad": {
            const target = windows.get(ev.windowId);
            if (!target) break;
            target.dispatchEvent(new Event("load"));
            break;
          }
          case "closeRequested": {
            // A native close request (close button, Cmd+W, Alt+F4). The
            // window stays open until this answers; see CLOSE_ANSWER_TIMEOUT
            // in cli/rt_desktop for what happens if it takes too long.
            const target = windows.get(ev.windowId);
            if (!target) {
              // No BrowserWindow (the initial window before the app adopts
              // it, a DevTools window): nothing can cancel the close.
              op_desktop_answer_close_request(ev.windowId, true);
              break;
            }
            // Past the timeout the window is already closed, so the event
            // only reports it.
            const cancelable = !target.isClosed();
            const close = target.dispatchEvent(new Event("close", { cancelable }));
            if (!cancelable) break;
            if (close) {
              // close() rather than the op: it hides a WebGPU window instead
              // of destroying it.
              target.close();
            } else {
              op_desktop_answer_close_request(ev.windowId, false);
            }
            break;
          }
          case "runtimeError": {
            dispatchEvent(new ErrorEvent("error", {
              message: ev.message,
              error: new Error(ev.message),
            }));
            break;
          }
          case "dockMenuClick": {
            for (const d of docks) {
              d.dispatchEvent(new CustomEvent("menuclick", {
                detail: { id: ev.id },
              }));
            }
            break;
          }
          case "dockReopen": {
            for (const d of docks) {
              d.dispatchEvent(new CustomEvent("reopen", {
                detail: { hasVisibleWindows: ev.hasVisibleWindows },
              }));
            }
            break;
          }
          case "trayClick": {
            const target = trays.get(ev.trayId);
            if (!target) break;
            target.dispatchEvent(new MouseEvent("click"));
            break;
          }
          case "trayDoubleClick": {
            const target = trays.get(ev.trayId);
            if (!target) break;
            target.dispatchEvent(new MouseEvent("dblclick"));
            break;
          }
          case "trayMenuClick": {
            const target = trays.get(ev.trayId);
            if (!target) break;
            target.dispatchEvent(new CustomEvent("menuclick", {
              detail: { id: ev.id },
            }));
            break;
          }
          case "notificationShow": {
            const target = notifications.get(ev.notificationId);
            if (!target) break;
            target.dispatchEvent(new Event("show"));
            break;
          }
          case "notificationClick": {
            const target = notifications.get(ev.notificationId);
            if (!target) break;
            target.dispatchEvent(new Event("click"));
            break;
          }
          case "notificationClose": {
            const target = notifications.get(ev.notificationId);
            notifications.delete(ev.notificationId);
            if (!target) break;
            target.dispatchEvent(new Event("close"));
            break;
          }
          case "notificationError": {
            // notificationId === 0 means the backend rejected the show
            // before any instance was registered. Per spec, errors only
            // fire on the instance — best-effort dispatch to whichever
            // instance is registered under that id (or none for id 0).
            const target = notifications.get(ev.notificationId);
            if (!target) break;
            target.dispatchEvent(new Event("error"));
            break;
          }
        }
      } catch (e) {
        console.error("Desktop event loop error:", e?.stack ?? e);
      }
    }
  })();
})();
"#;

/// Confirms a just-applied update in its trial launch. The standalone runtime
/// calls it once the main module has evaluated and the event loop has turned
/// once more. It doesn't confirm if an uncaught error has already started the
/// error exit (`op_desktop_exiting_on_error` in
/// `desktop_error_reporting_js`). Outside a trial launch it does nothing.
///
/// It runs no JS: user code has run by then and may have planted getters on
/// anything JS would read.
pub fn confirm_update_after_startup(state: &OpState) {
  if let Some(trial) = state
    .try_borrow::<AutoUpdateState>()
    .and_then(|s| s.update_trial.as_ref())
  {
    trial.confirm_after_startup();
  }
}

/// JS module that initializes auto-update APIs, with version and rollback
/// state baked in as literals. `supported` is false where the runtime can't
/// apply updates (Windows). With `release_public_key` (base64, from ende.json
/// `desktop.release.publicKey`), `Ende.autoUpdate` throws on a `url` other
/// than `release_base_url` or another `publicKey`; the patch op enforces the
/// same and verifies the manifest signature.
///
/// Load it as an internal module (`lazy_load_es_module_with_code` with an
/// `ext:` specifier), not as a script: it imports `op_desktop_apply_patch`
/// from `ext:core/ops`. That op stages native code for the next launch, so
/// bootstrap keeps it off the ops user code can reach, and only this module
/// gets it.
///
/// An internal module may import internals until its load returns, so the
/// load must run no code user code could have replaced. It loads before the
/// main module, and its top level uses only primordials; everything else runs
/// later, inside `Ende.autoUpdate`.
pub fn desktop_auto_update_js(
  version: Option<&str>,
  rolled_back: bool,
  release_base_url: Option<&str>,
  release_public_key: Option<&str>,
  supported: bool,
) -> String {
  format!(
    r#"import {{ core, primordials }} from "ext:core/mod.js";
import {{ op_desktop_apply_patch }} from "ext:core/ops";

(() => {{
  // The internal fetch, not the global one, which user code can replace:
  // with that, it could serve its own manifest and patch for the pinned URL.
  // `loadExtScript` is captured here; the fetch module loads on first use.
  const {{ loadExtScript, propReadOnly, propWritable }} = core;
  const {{ ObjectDefineProperties }} = primordials;

  const _version = {version};
  const _rolledBack = {rolled_back};
  const _releaseBaseUrl = {release_base_url};
  const _releasePublicKey = {release_public_key};
  const _supported = {supported};

  const ROLLBACK_REASON = "Update failed to start, rolled back.";

  let autoUpdateTimer = null;

  function isHttpsUrl(u) {{
    try {{
      const parsed = new URL(u);
      return parsed.protocol === "https:";
    }} catch {{
      return false;
    }}
  }}

  function autoUpdate(urlOrOpts) {{
    const opts = typeof urlOrOpts === "string"
      ? {{ url: urlOrOpts }}
      : (urlOrOpts ?? {{}});
    const {{
      url = _releaseBaseUrl,
      interval,
      onUpdateReady,
      onRollback,
      publicKey,
    }} = opts;

    if (_rolledBack && typeof onRollback === "function") {{
      queueMicrotask(() => {{
        try {{ onRollback(ROLLBACK_REASON); }} catch (e) {{
          console.error("Ende.autoUpdate onRollback threw:", e);
        }}
      }});
    }}

    if (_releasePublicKey !== null) {{
      // The key built into the app pins its updates to the release URL built
      // in. The patch op checks both again; this tells the developer.
      if (
        typeof url !== "string" ||
        url.replace(/\/$/, "") !== _releaseBaseUrl.replace(/\/$/, "")
      ) {{
        throw new Error(
          `Ende.autoUpdate: url ${{url}} isn't the update URL built into the app (ende.json desktop.release.baseUrl)`,
        );
      }}
      if (publicKey !== undefined) {{
        if (
          typeof publicKey !== "string" ||
          publicKey.trim() !== _releasePublicKey
        ) {{
          throw new Error(
            "Ende.autoUpdate: publicKey isn't the key built into the app (ende.json desktop.release.publicKey)",
          );
        }}
        console.warn(
          "Ende.autoUpdate: the publicKey option is deprecated; the app checks updates with the key from ende.json desktop.release.publicKey",
        );
      }}
    }}

    if (!_supported) {{
      console.warn(
        "Ende.autoUpdate: auto-update isn't supported on Windows yet, skipping",
      );
      return;
    }}
    if (!_version) {{
      console.warn("Ende.autoUpdate: no version in ende.json, skipping");
      return;
    }}
    if (typeof url !== "string" || url.length === 0) {{
      console.warn("Ende.autoUpdate: missing 'url' option, skipping");
      return;
    }}
    if (!isHttpsUrl(url)) {{
      console.error(
        "Ende.autoUpdate: refusing non-https url (got %s); ignoring.", url,
      );
      return;
    }}

    const base = url.replace(/\/$/, "");
    const te = new TextEncoder();
    if (_releasePublicKey === null && !publicKey) {{
      console.warn(
        `Ende.autoUpdate: no public key, so the app installs unsigned updates from ${{base}}. Set desktop.release.publicKey in ende.json to only take updates signed with your key.`,
      );
    }}

    const check = async () => {{
      try {{
        const {{ fetch: internalFetch }} = loadExtScript(
          "ext:ende_fetch/26_fetch.js",
        );
        const resp = await internalFetch(base + "/latest.json", {{
          cache: "no-store",
          redirect: "error",
        }});
        if (!resp.ok) return;
        const manifestText = await resp.text();
        let manifest;
        try {{
          manifest = JSON.parse(manifestText);
        }} catch {{
          console.warn("Ende.autoUpdate: latest.json is not valid JSON");
          return;
        }}
        if (manifest.version === _version) return;

        // The bytes and signature the patch op checks. It verifies the
        // signature and takes the patch hashes from these bytes, so nothing
        // here is trusted.
        let payload = manifestText;
        let signature = "";
        if (_releasePublicKey !== null || publicKey) {{
          const sig = manifest.signature;
          if (typeof sig !== "string" || !sig) {{
            console.error(
              "Ende.autoUpdate: the manifest has no signature, but updates must be signed",
            );
            return;
          }}
          // Signature is computed over the manifest with the `signature` field
          // removed, serialized canonically. To avoid depending on a JCS
          // implementation, signers must put the signature on a top-level
          // `signature` field and include the rest of the manifest verbatim
          // under a `signed` field (string). The patch op verifies that string.
          const signed = manifest.signed;
          if (typeof signed !== "string") {{
            console.error(
              "Ende.autoUpdate: signed manifest must include a `signed` string field",
            );
            return;
          }}
          payload = signed;
          signature = sig;
          try {{
            manifest = JSON.parse(signed);
          }} catch {{
            console.error("Ende.autoUpdate: signed payload is not valid JSON");
            return;
          }}
          if (manifest.version === _version) return;
        }}

        const patchEntry = manifest.patches?.[_version];
        if (!patchEntry) {{
          console.warn("Ende.autoUpdate: no patch available for",
            _version, "->", manifest.version);
          return;
        }}
        // Accept either a string (legacy/unsafe) or
        // {{ name, sha256, targetSha256 }}. Both SHA-256s are required — the
        // patch op reads them from the manifest and refuses the patch
        // otherwise. Without `targetSha256` (manifests
        // written for older Ende versions), nothing is downloaded: a patch
        // applied to the wrong library would be staged unnoticed.
        const patchName = typeof patchEntry === "string"
          ? patchEntry
          : patchEntry?.name;
        const patchSha256 = typeof patchEntry === "object"
          ? patchEntry?.sha256
          : undefined;
        const targetSha256 = typeof patchEntry === "object"
          ? patchEntry?.targetSha256
          : undefined;
        if (!patchName) {{
          console.error("Ende.autoUpdate: malformed patch entry");
          return;
        }}
        if (typeof patchSha256 !== "string" || patchSha256.length !== 64) {{
          console.error(
            "Ende.autoUpdate: manifest patch entry must include sha256",
          );
          return;
        }}
        if (typeof targetSha256 !== "string" || targetSha256.length !== 64) {{
          console.error(
            "Ende.autoUpdate: manifest patch entry must include targetSha256, the SHA-256 of the patched library; not updating",
          );
          return;
        }}
        const patchResp = await internalFetch(base + "/" + patchName, {{
          cache: "no-store",
          redirect: "error",
        }});
        if (!patchResp.ok) return;
        const patchBytes = new Uint8Array(await patchResp.arrayBuffer());
        const staged = op_desktop_apply_patch(base, te.encode(payload), signature, publicKey ?? "", patchBytes);
        if (!staged) return;
        if (typeof onUpdateReady === "function") {{
          try {{ onUpdateReady(manifest.version); }} catch (e) {{
            console.error("Ende.autoUpdate onUpdateReady threw:", e);
          }}
        }}
        if (autoUpdateTimer) {{
          clearInterval(autoUpdateTimer);
          autoUpdateTimer = null;
        }}
      }} catch (e) {{
        console.warn("Ende.autoUpdate: check failed:", e.message);
      }}
    }};

    setTimeout(check, 1000);
    if (interval) {{
      autoUpdateTimer = setInterval(check, interval);
    }}
  }}

  ObjectDefineProperties(Ende, {{
    desktopVersion: propReadOnly(_version),
    autoUpdate: propWritable(autoUpdate),
  }});
}})();
"#,
    version = serde_json::to_string(&version).unwrap(),
    rolled_back = if rolled_back { "true" } else { "false" },
    release_base_url = serde_json::to_string(&release_base_url).unwrap(),
    release_public_key = serde_json::to_string(&release_public_key).unwrap(),
    supported = if supported { "true" } else { "false" },
  )
}

/// JS code that initializes error reporting. Installs `"error"` and
/// `"unhandledrejection"` listeners that show a native alert and
/// optionally POST error reports to a configured URL.
pub fn desktop_error_reporting_js(
  url: Option<&str>,
  version: Option<&str>,
) -> String {
  format!(
    r#"(() => {{
  const {{
    op_desktop_alert_async,
    op_desktop_exiting_on_error,
    op_desktop_send_error_report,
  }} = Ende[Ende.internal].core.ops;
  const _errorReportingUrl = {url};
  const _appVersion = {version};
  // Set once the first error has taken over the exit. The dialog it shows
  // is what keeps the process alive, so later errors only log and report —
  // which also keeps at most one error dialog on screen rather than
  // stacking one per rejection.
  let _exiting = false;

  function handleError(ev, err, message, stack) {{
    // Always reach stderr first: the dialog below is best-effort, and in
    // headless/hidden-window runs it's the only place the error surfaces
    // at all (#36393).
    //
    // Log the error object itself when there is one. `preventDefault()`
    // below suppresses Ende's own uncaught-error output, and passing the
    // object keeps that path's formatting (console.error inspects an Error
    // into its formatted stack); flattening to `String(message)` plus a raw
    // stack string would hand a developer watching a terminal strictly less
    // than they get today.
    if (err !== null && err !== undefined) {{
      console.error("Uncaught (desktop):", err);
    }} else {{
      console.error("Uncaught (desktop):", String(message));
      if (stack) console.error(String(stack));
    }}

    if (_errorReportingUrl) {{
      const body = JSON.stringify({{
        version: 1,
        message: String(message),
        stack: stack ?? null,
        appVersion: _appVersion,
        timestamp: new Date().toISOString(),
        platform: Ende.build.os,
        arch: Ende.build.arch,
      }});
      // The destination is not passed from JS — the op reads the
      // operator-configured `error_reporting_url` from native state so an
      // untrusted caller can't retarget it. `_errorReportingUrl` here only
      // gates whether there's anything to report.
      op_desktop_send_error_report(body);
    }}

    // Take over the default handling. Letting this listener return without
    // preventing it tears the runtime down immediately, which would cut the
    // dialog off before it appeared — the old blocking `alert` was what held
    // the process open. Instead the dialog goes up on its own thread, the
    // event loop keeps running (timers, servers and the SIGTERM handler stay
    // live, which is the #36393 fix), and we exit once it's dismissed.
    ev.preventDefault();
    if (_exiting) return;
    _exiting = true;
    // An update on trial must not be confirmed now
    // (`confirm_update_after_startup`).
    op_desktop_exiting_on_error();

    let shown;
    try {{
      shown = op_desktop_alert_async("Application Error", String(message));
    }} catch (_) {{
      Ende.exit(1);
      return;
    }}
    // Exit on rejection too: a dialog we can't show must not strand the app.
    shown.then(() => Ende.exit(1), () => Ende.exit(1));
  }}

  addEventListener("error", (ev) => {{
    if (ev.defaultPrevented) return;
    const err = ev.error;
    handleError(
      ev,
      err,
      err?.message ?? ev.message ?? "Unknown error",
      err?.stack ?? null,
    );
  }});

  addEventListener("unhandledrejection", (ev) => {{
    if (ev.defaultPrevented) return;
    const err = ev.reason;
    handleError(
      ev,
      err,
      err?.message ?? String(err ?? "Unhandled promise rejection"),
      err?.stack ?? null,
    );
  }});
}})();
"#,
    url = serde_json::to_string(&url).unwrap(),
    version = serde_json::to_string(&version).unwrap(),
  )
}

/// (Ende only.) Where a desktop app's `desktop.resources` and
/// `desktop.sidecars` are, absolute. Computed once at startup from the
/// runtime library's own path and the app's `desktop_bundle` metadata; no
/// environment variable changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopBundlePaths {
  pub resource_dir: String,
  /// Whether the app has any resources, and so read access to
  /// `resource_dir`.
  pub has_resources: bool,
  /// Each sidecar's name and path, in the config's order.
  pub sidecars: Vec<(String, String)>,
}

impl DesktopBundlePaths {
  /// The paths for `bundle` in an app whose runtime library is in
  /// `library_dir`, an absolute path.
  pub fn new(
    bundle: &ende_lib::standalone::binary::DesktopBundleMetadata,
    library_dir: &Path,
  ) -> Self {
    let sidecar_dir = join_bundle_dir(library_dir, &bundle.sidecar_dir);
    Self {
      resource_dir: join_bundle_dir(library_dir, &bundle.resource_dir)
        .to_string_lossy()
        .into_owned(),
      has_resources: bundle.has_resources,
      sidecars: bundle
        .sidecars
        .iter()
        .map(|sidecar| {
          (
            sidecar.name.clone(),
            sidecar_dir
              .join(&sidecar.file_name)
              .to_string_lossy()
              .into_owned(),
          )
        })
        .collect(),
    }
  }
}

/// `dir` joined with `relative`, a `/`-separated `desktop_bundle` dir, `..`
/// taking off a component.
fn join_bundle_dir(dir: &Path, relative: &str) -> PathBuf {
  let mut path = dir.to_path_buf();
  for part in relative.split('/') {
    match part {
      "" | "." => {}
      ".." => {
        path.pop();
      }
      part => path.push(part),
    }
  }
  path
}

/// (Ende only.) JS module that defines `Ende.resourceDir`,
/// `Ende.resourcePath` and `Ende.sidecarPath` from `paths`. With `windows`,
/// `\` separates path components too, and paths are joined with it.
///
/// Load it as an internal module, like `desktop_auto_update_js`: its
/// functions run after user code, which may have replaced globals, so they
/// use primordials only.
pub fn desktop_bundle_js(paths: &DesktopBundlePaths, windows: bool) -> String {
  let declared = if paths.sidecars.is_empty() {
    "none".to_string()
  } else {
    paths
      .sidecars
      .iter()
      .map(|(name, _)| format!("\"{name}\""))
      .collect::<Vec<_>>()
      .join(", ")
  };
  format!(
    r#"import {{ core, primordials }} from "ext:core/mod.js";

(() => {{
  const {{ propReadOnly, propWritable }} = core;
  const {{
    ArrayPrototypeJoin,
    ArrayPrototypePush,
    ObjectDefineProperties,
    TypeError,
  }} = primordials;

  const _resourceDir = {resource_dir};
  const _sidecars = {sidecars};
  const _declared = {declared};
  const _windows = {windows};
  const _separator = _windows ? "\\" : "/";

  function isSeparator(c) {{
    return c === "/" || (_windows && c === "\\");
  }}

  function isAsciiLetter(c) {{
    return (c >= "a" && c <= "z") || (c >= "A" && c <= "Z");
  }}

  function resourcePath(path) {{
    if (typeof path !== "string") {{
      throw new TypeError(
        `Ende.resourcePath: path must be a string, got ${{typeof path}}`,
      );
    }}
    if (
      path[0] === "/" || path[0] === "\\" ||
      (path.length >= 2 && path[1] === ":" && isAsciiLetter(path[0]))
    ) {{
      throw new TypeError(
        `Ende.resourcePath: "${{path}}" is absolute; pass a path relative to Ende.resourceDir`,
      );
    }}
    const parts = [];
    let part = "";
    for (let i = 0; i <= path.length; i++) {{
      if (i < path.length && !isSeparator(path[i])) {{
        part += path[i];
        continue;
      }}
      if (part === "..") {{
        throw new TypeError(
          `Ende.resourcePath: "${{path}}" can't contain "..": resources are only inside Ende.resourceDir`,
        );
      }}
      if (part !== "" && part !== ".") ArrayPrototypePush(parts, part);
      part = "";
    }}
    if (parts.length === 0) return _resourceDir;
    return _resourceDir + _separator + ArrayPrototypeJoin(parts, _separator);
  }}

  function sidecarPath(name) {{
    if (typeof name !== "string") {{
      throw new TypeError(
        `Ende.sidecarPath: name must be a string, got ${{typeof name}}`,
      );
    }}
    for (let i = 0; i < _sidecars.length; i++) {{
      if (_sidecars[i][0] === name) return _sidecars[i][1];
    }}
    throw new TypeError(
      `Ende.sidecarPath: the app has no sidecar "${{name}}"; "desktop.sidecars" in ende.json has ${{_declared}}`,
    );
  }}

  ObjectDefineProperties(Ende, {{
    resourceDir: propReadOnly(_resourceDir),
    resourcePath: propWritable(resourcePath),
    sidecarPath: propWritable(sidecarPath),
  }});
}})();
"#,
    resource_dir = serde_json::to_string(&paths.resource_dir).unwrap(),
    sidecars = serde_json::to_string(&paths.sidecars).unwrap(),
    declared = serde_json::to_string(&declared).unwrap(),
    windows = if windows { "true" } else { "false" },
  )
}

pub use ende_runtime::ops::desktop::DesktopEvent;
pub use ende_runtime::ops::desktop::DesktopEventReceiver;
pub use ende_runtime::ops::desktop::DesktopEventSender;
pub use ende_runtime::ops::desktop::InitialWindowId;
pub use ende_runtime::ops::desktop::PendingBindCall;
pub use ende_runtime::ops::desktop::PendingBindResponses;
pub use ende_runtime::ops::desktop::create_desktop_event_channel;
pub use ende_runtime::ops::desktop::register_bind_call;

/// Place the DesktopApi and optional AutoUpdateState into OpState.
/// The ops are already registered in the snapshot; this just provides
/// the runtime implementation.
pub fn init_desktop_state(
  state: &mut OpState,
  api: Box<dyn DesktopApi>,
  auto_update: Option<AutoUpdateState>,
) {
  let api: Arc<dyn DesktopApi> = Arc::from(api);
  state.put::<Arc<dyn DesktopApi>>(api);
  if let Some(au) = auto_update {
    state.put::<AutoUpdateState>(au);
  }
}

pub use ende_lib::util::net::allocate_random_port;

#[cfg(test)]
mod tests {
  use super::DESKTOP_JS;
  use super::desktop_auto_update_js;
  use super::desktop_error_reporting_js;

  // --- DESKTOP_JS structural invariants ---
  //
  // DESKTOP_JS is an 800+ line string baked into the binary. We can't
  // cheaply exec it in a v8 isolate from here, but the asserts below
  // pin the regressions that motivated this whole fix: the "Ende.env
  // throws NotCapable and aborts the IIFE" bug from May 2026.

  #[test]
  fn desktop_js_wraps_binding_trace_env_read_in_try_catch() {
    // The original bug: `Ende.env.get("ENDE_DESKTOP_MUX_WS")` threw
    // NotCapable when --allow-env wasn't granted, aborting the rest of
    // DESKTOP_JS. The fix is to wrap that read in try/catch and let it
    // soft-fail. A regression that removed the try/catch would
    // reintroduce the "blank window where nothing works" failure mode.
    let near = locate_around(DESKTOP_JS, "ENDE_DESKTOP_MUX_WS");
    assert!(
      near.contains("try {") || near.contains("try{"),
      "ENDE_DESKTOP_MUX_WS read must be wrapped in try/catch; got:\n{near}"
    );
  }

  #[test]
  fn desktop_js_installs_alert_confirm_prompt_overrides() {
    // The renderer reaches `op_desktop_alert/confirm/prompt` through
    // these globalThis overrides; the assignment lines must survive.
    // Each must reference its op so a stub/no-op replacement would
    // fail the check.
    assert!(DESKTOP_JS.contains("op_desktop_alert"));
    assert!(DESKTOP_JS.contains("op_desktop_confirm"));
    assert!(DESKTOP_JS.contains("op_desktop_prompt"));
    assert!(DESKTOP_JS.contains("globalThis"));
  }

  #[test]
  fn desktop_js_installs_recv_event_loop() {
    // The event-loop IIFE at the bottom polls `op_desktop_recv_event`
    // and dispatches to BrowserWindow listeners. Without this code path
    // mouse / keyboard / focus / resize events would never reach JS,
    // exactly the symptom from the original bug report.
    assert!(
      DESKTOP_JS.contains("op_desktop_recv_event"),
      "DESKTOP_JS must call op_desktop_recv_event"
    );
  }

  #[test]
  fn desktop_js_installs_notification_permission_getter() {
    // Notification.permission is a synchronous spec-mandated getter.
    // A regression that turned the property definition into a plain
    // value would break feature-detection in user code.
    assert!(DESKTOP_JS.contains("Notification"));
    assert!(DESKTOP_JS.contains("permission"));
    assert!(DESKTOP_JS.contains("requestPermission"));
  }

  #[test]
  fn desktop_js_installs_navigator_permissions() {
    assert!(DESKTOP_JS.contains("navigator"));
    assert!(DESKTOP_JS.contains("permissions"));
    assert!(DESKTOP_JS.contains("PermissionStatus"));
  }

  #[test]
  fn desktop_js_installs_navigator_clipboard() {
    // Assert on code, not prose: every one of "navigator", "clipboard",
    // "readText" and "writeText" also appears in the comment block above the
    // implementation, so substring checks on those words alone would still
    // pass with the whole class deleted.
    assert!(
      DESKTOP_JS.contains("class Clipboard extends EventTarget"),
      "Clipboard must be a real EventTarget subclass"
    );
    assert!(
      DESKTOP_JS.contains("async readText()"),
      "readText must be defined on the class"
    );
    assert!(
      DESKTOP_JS.contains("async writeText(data)"),
      "writeText must be defined on the class"
    );
    // Installed as a prototype getter on Navigator, as in browsers, rather
    // than an own data property on the instance.
    assert!(
      DESKTOP_JS.contains("defineProperty(NavigatorPrototype, \"clipboard\""),
      "clipboard must be installed on Navigator.prototype"
    );
    // The constructor is not reachable, and the receiver is checked.
    assert!(
      DESKTOP_JS.contains("webidl.illegalConstructor()"),
      "Clipboard must not be constructible"
    );
    assert!(
      DESKTOP_JS.contains("webidl.assertBranded(this, ClipboardPrototype)"),
      "the text methods must assert a branded receiver"
    );
  }

  #[test]
  fn desktop_js_clipboard_awaits_the_ops() {
    // The ops are async so a slow clipboard owner can't freeze the runtime
    // (see op_desktop_read_clipboard_text). That only holds if the JS side
    // actually awaits them — dropping the `await` would return a pending
    // promise as the text and silently break `readText()`.
    assert!(
      DESKTOP_JS.contains("await op_desktop_read_clipboard_text()"),
      "readText must await the op"
    );
    assert!(
      DESKTOP_JS.contains("await op_desktop_write_clipboard_text(data)"),
      "writeText must await the op"
    );
  }

  #[test]
  fn desktop_js_installs_browser_window_constructor() {
    assert!(DESKTOP_JS.contains("Ende.BrowserWindow"));
    // The original BrowserWindow is wrapped so per-window state is
    // recorded.
    assert!(DESKTOP_JS.contains("windows.set"));
    assert!(DESKTOP_JS.contains(
      "internals.defineEventHandler(BrowserWindowPrototype, \"load\")"
    ));
    assert!(DESKTOP_JS.contains("case \"pageLoad\""));
    assert!(DESKTOP_JS.contains("dispatchEvent(new Event(\"load\"))"));
  }

  #[test]
  fn desktop_js_close_event_is_cancelable_and_answered() {
    // denoland/deno#36973: the window stays open until JS answers a native
    // close request. A `close` listener can cancel it; otherwise, and for a
    // window with no BrowserWindow, JS closes the window.
    assert!(
      DESKTOP_JS
        .contains("dispatchEvent(new Event(\"close\", { cancelable }))")
    );
    assert!(
      DESKTOP_JS.contains("op_desktop_answer_close_request(ev.windowId, true)")
    );
    assert!(
      DESKTOP_JS
        .contains("op_desktop_answer_close_request(ev.windowId, false)")
    );
    assert!(DESKTOP_JS.contains("target.close();"));
  }

  #[test]
  fn desktop_js_interposes_on_native_registry_methods() {
    assert!(
      DESKTOP_JS.contains("BrowserWindowPrototype.bind = function(name, fn)")
    );
    assert!(
      DESKTOP_JS.contains("BrowserWindowPrototype.unbind = function(name)")
    );
    assert!(DESKTOP_JS.contains("TrayPrototype.destroy = function()"));
    assert!(DESKTOP_JS.contains(
      "const privateDesktopBind = Symbol.for(\"Deno_privateDesktopBind\")"
    ));
    assert!(DESKTOP_JS.contains(
      "const privateDesktopUnbind = Symbol.for(\"Deno_privateDesktopUnbind\")"
    ));
    assert!(
      DESKTOP_JS.contains(
        "BrowserWindowPrototype[privateDesktopBind].call(this, name)"
      )
    );
    assert!(DESKTOP_JS.contains(
      "BrowserWindowPrototype[privateDesktopUnbind].call(this, name)"
    ));
    assert!(DESKTOP_JS.contains("Deno_privateDesktopTrayDestroy"));
    assert!(
      DESKTOP_JS
        .contains("TrayPrototype[privateDesktopTrayDestroy].call(this)")
    );
  }

  // --- desktop_auto_update_js ---

  #[test]
  fn auto_update_js_inlines_version_as_json_literal() {
    let js = desktop_auto_update_js(Some("1.2.3"), false, None, None, true);
    // The version must be a JSON-quoted string, not a bare identifier:
    // we feed it through serde_json::to_string. A regression that
    // dropped the quoting would produce invalid JS for any non-trivial
    // version (e.g. `1.2.3-alpha`).
    assert!(
      js.contains(r#""1.2.3""#),
      "version must be quoted; got: {js}"
    );
    assert!(js.contains("const _version ="));
    assert!(js.contains("const _rolledBack = false"));
    // Confirming here, before the main module loads, kept updates whose
    // startup code throws; the runtime confirms after the load instead.
    assert!(!js.contains("op_desktop_confirm_update"));
  }

  #[test]
  fn auto_update_js_needs_the_patched_library_hash() {
    let js = desktop_auto_update_js(Some("1.0.0"), false, None, None, true);
    assert!(js.contains("patchEntry?.targetSha256"));
    assert!(js.contains("must include targetSha256"));
    // The op takes the hashes from the manifest it verifies, not from JS.
    assert!(js.contains(
      "op_desktop_apply_patch(base, te.encode(payload), signature, publicKey ?? \"\", patchBytes)"
    ));
  }

  #[test]
  fn uncaught_error_exit_blocks_the_update_confirmation() {
    let js = desktop_error_reporting_js(None, None);
    let exiting = js.find("_exiting = true;").unwrap();
    let blocked = js.find("op_desktop_exiting_on_error();").unwrap();
    assert!(exiting < blocked);
    assert!(!js.contains("desktopExitingOnError"));
  }

  #[test]
  fn auto_update_js_serializes_none_as_null_literal() {
    let js = desktop_auto_update_js(None, true, None, None, true);
    assert!(js.contains("const _version = null"));
    assert!(js.contains("const _rolledBack = true"));
    assert!(js.contains("const _releaseBaseUrl = null"));
  }

  #[test]
  fn auto_update_js_inlines_release_base_url() {
    // The configured `desktop.release.baseUrl` is baked in as the default
    // `url` for `Ende.autoUpdate`, so a no-arg call uses it.
    let js = desktop_auto_update_js(
      Some("1.0.0"),
      false,
      Some("https://releases.example/app"),
      None,
      true,
    );
    assert!(
      js.contains(r#"const _releaseBaseUrl = "https://releases.example/app""#),
      "release base url must be quoted; got: {js}"
    );
    assert!(js.contains("url = _releaseBaseUrl"));
  }

  #[test]
  fn auto_update_js_says_when_the_platform_has_no_auto_update() {
    // Windows has no auto-update; an app there has no version to offer
    // either, so saying "no version in ende.json" would send its developer
    // looking in the wrong place.
    let js = desktop_auto_update_js(None, false, None, None, false);
    assert!(js.contains("const _supported = false"));
    let check = js.find("if (!_supported)").expect("no platform check");
    assert!(
      js[check..]
        .trim_start_matches("if (!_supported) {")
        .trim_start()
        .starts_with("console.warn(")
    );
    let message = js
      .find("auto-update isn't supported on Windows yet")
      .expect("no unsupported message");
    assert!(check < message);
    assert!(message < js.find("no version in ende.json").unwrap());
    // The rollback report comes first, as on other platforms.
    assert!(js.find("onRollback(ROLLBACK_REASON)").unwrap() < check);
    let js = desktop_auto_update_js(Some("1.0.0"), false, None, None, true);
    assert!(js.contains("const _supported = true"));
  }

  #[tokio::test(flavor = "current_thread")]
  async fn auto_update_reaches_the_patch_op_that_user_code_cannot() {
    // `op_desktop_apply_patch` stages native code for the next launch, so
    // user code must not reach it through `Ende[Ende.internal].core.ops`
    // (bootstrap strips it from there). The updater module imports it from
    // `ext:core/ops` instead. This runtime's user-visible ops are empty, and
    // the internal fetch serves a manifest and a few dummy patch bytes. With
    // no `AutoUpdateState` the op refuses, which shows it was reached.
    let sha = "0".repeat(64);
    let manifest = serde_json::json!({
      "version": "2.0.0",
      "patches": {
        "1.0.0": { "name": "p.bin", "sha256": sha, "targetSha256": sha },
      },
    })
    .to_string();
    let mut runtime = updater_runtime(false, None, &manifest);
    let messages = run_js(
      &mut runtime,
      r#"Ende.autoUpdate("https://releases.example"); check();"#.to_string(),
      "messages.join('\\n')",
    )
    .await;
    assert_eq!(
      messages.lines().last(),
      Some("Ende.autoUpdate: check failed: Auto-update state not initialized")
    );
  }

  #[tokio::test(flavor = "current_thread")]
  async fn auto_update_warns_when_updates_are_unsigned() {
    // With no key built in and none passed, any manifest is taken unsigned.
    // The build only warns when `desktop.release.baseUrl` is set, so the
    // call says it too.
    let unsigned = "Ende.autoUpdate: no public key, so the app installs unsigned updates from https://releases.example. Set desktop.release.publicKey in ende.json to only take updates signed with your key.";
    let key = b64(&release_key().verifying_key().to_bytes());
    for (pinned, call, warns) in [
      (
        false,
        r#"Ende.autoUpdate("https://releases.example/")"#.to_string(),
        true,
      ),
      (
        false,
        format!(
          r#"Ende.autoUpdate({{ url: "https://releases.example", publicKey: "{key}" }})"#
        ),
        false,
      ),
      (true, format!(r#"Ende.autoUpdate("{RELEASE_URL}")"#), false),
    ] {
      let mut runtime = updater_runtime(pinned, None, "{}");
      let messages =
        run_js(&mut runtime, call.clone(), "messages.join('\\n')").await;
      assert_eq!(messages.contains(unsigned), warns, "{call}: {messages}");
    }
  }

  /// A runtime with the desktop ops and `AutoUpdateState` for a trial
  /// launch of `dylib`, and internals user code can write to (the real
  /// runtime's view is frozen; this is the worse case).
  fn trial_runtime(dylib: &std::path::Path) -> ende_core::JsRuntime {
    let mut runtime = ende_core::JsRuntime::new(ende_core::RuntimeOptions {
      extensions: vec![ende_runtime::ops::desktop::ende_desktop::init()],
      ..Default::default()
    });
    runtime.op_state().borrow_mut().put(super::AutoUpdateState {
      dylib_path: dylib.to_path_buf(),
      app_version: Some("1.0.0".to_string()),
      rolled_back: false,
      update_trial: Some(super::UpdateTrial::new(dylib)),
      pinned: None,
      bundle_hash: None,
    });
    runtime
      .execute_script(
        "setup.js",
        r#"
        Ende.internal = Symbol("Deno.internal");
        Ende[Ende.internal] = { core: { ops: Ende.core.ops } };
        "#,
      )
      .unwrap();
    runtime
  }

  #[test]
  fn update_is_confirmed_without_running_js() {
    // The confirmation runs after the main module, when user code has had
    // its chance to plant getters on internals. It must not read any.
    let dir = test_util::TempDir::new();
    let dylib = dir.path().join("libapp.dylib").to_path_buf();
    let mut runtime = trial_runtime(&dylib);
    runtime
      .execute_script(
        "user.js",
        r#"
        globalThis.touched = false;
        Object.defineProperty(Ende[Ende.internal], "desktopExitingOnError", {
          get() { touched = true; return false; },
        });
        "#,
      )
      .unwrap();
    super::confirm_update_after_startup(&runtime.op_state().borrow());
    assert!(dylib.with_extension("dylib.update-ok").exists());
    let touched = runtime.execute_script("touched.js", "touched").unwrap();
    ende_core::scope!(scope, runtime);
    assert!(!ende_core::v8::Local::new(scope, touched).is_true());
  }

  #[test]
  fn uncaught_error_exit_keeps_the_update_unconfirmed() {
    let dir = test_util::TempDir::new();
    let dylib = dir.path().join("libapp.dylib").to_path_buf();
    let mut runtime = trial_runtime(&dylib);
    runtime
      .execute_script(
        "error.js",
        "Ende[Ende.internal].core.ops.op_desktop_exiting_on_error();",
      )
      .unwrap();
    super::confirm_update_after_startup(&runtime.op_state().borrow());
    assert!(!dylib.with_extension("dylib.update-ok").exists());
  }

  #[test]
  fn auto_update_js_blocks_non_https_manifest_url() {
    // Anti-downgrade defence: the auto-update path must refuse to
    // fetch its manifest over http://, gopher://, file://, etc. A
    // change that loosened this check is a security regression.
    let js = desktop_auto_update_js(Some("1.0.0"), false, None, None, true);
    assert!(js.contains("isHttpsUrl"));
    assert!(js.contains("https:"));
  }

  // --- update key and URL pinned at build ---

  const RELEASE_URL: &str = "https://releases.example/app";

  fn release_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[7u8; 32])
  }

  fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
  }

  /// A bare runtime with the auto-update module of a 1.0.0 app built with
  /// `RELEASE_URL` and, if `pinned`, `release_key()`. The internal fetch
  /// (`ext:ende_fetch/26_fetch.js`, here a stand-in) serves `latest_json` and
  /// three dummy patch bytes and records what it fetched in `fetched`. There
  /// is no global `fetch`. `console` collects messages in `messages`;
  /// `check()` runs the scheduled update check.
  fn updater_runtime(
    pinned: bool,
    auto_update: Option<super::AutoUpdateState>,
    latest_json: &str,
  ) -> ende_core::JsRuntime {
    // Lazy ext scripts are an IIFE returning their exports.
    let internal_fetch = format!(
      r#"(function () {{
      const fetched = [];
      globalThis.fetched = fetched;
      async function fetch(url, init) {{
        if (init?.redirect !== "error") throw new Error("follows redirects");
        fetched.push(url);
        return {{
          ok: true,
          text: async () => {latest_json},
          arrayBuffer: async () => new Uint8Array([1, 2, 3]).buffer,
        }};
      }}
      return {{ fetch }};
      }})();"#,
      latest_json = serde_json::to_string(latest_json).unwrap(),
    );
    let fetch_ext = ende_core::Extension {
      name: "ende_fetch",
      lazy_loaded_js_files: std::borrow::Cow::Owned(vec![
        ende_core::ExtensionFileSource::new_computed(
          "ext:ende_fetch/26_fetch.js",
          internal_fetch.into(),
        ),
      ]),
      ..Default::default()
    };
    let mut runtime = ende_core::JsRuntime::new(ende_core::RuntimeOptions {
      extensions: vec![
        fetch_ext,
        ende_runtime::ops::desktop::ende_desktop::init(),
      ],
      ..Default::default()
    });
    if let Some(state) = auto_update {
      runtime.op_state().borrow_mut().put(state);
    }
    runtime
      .execute_script(
        "setup.js",
        r#"
        Ende.internal = Symbol("Deno.internal");
        Ende[Ende.internal] = { core: { ops: {} } };
        globalThis.messages = [];
        globalThis.console = {
          warn: (...args) => messages.push(args.join(" ")),
          error: (...args) => messages.push(args.join(" ")),
        };
        globalThis.URL = class {
          constructor(url) {
            this.protocol = url.slice(0, url.indexOf(":") + 1);
          }
        };
        globalThis.TextEncoder = class {
          encode(text) {
            return new Uint8Array([...text].map((c) => c.charCodeAt(0)));
          }
        };
        globalThis.setTimeout = (fn) => { globalThis.check = fn; };
        "#,
      )
      .unwrap();
    let public_key =
      pinned.then(|| b64(&release_key().verifying_key().to_bytes()));
    runtime
      .lazy_load_es_module_with_code(
        "ext:ende_desktop/auto_update.js",
        desktop_auto_update_js(
          Some("1.0.0"),
          false,
          Some(RELEASE_URL),
          public_key.as_deref(),
          true,
        ),
      )
      .unwrap();
    runtime
  }

  /// Runs `code`, then the event loop, and returns `expression`.
  async fn run_js(
    runtime: &mut ende_core::JsRuntime,
    code: String,
    expression: &'static str,
  ) -> String {
    runtime.execute_script("user.js", code).unwrap();
    runtime
      .run_event_loop(ende_core::PollEventLoopOptions::default())
      .await
      .unwrap();
    let value = runtime.execute_script("value.js", expression).unwrap();
    ende_core::scope!(scope, runtime);
    ende_core::v8::Local::new(scope, value).to_rust_string_lossy(scope)
  }

  #[tokio::test(flavor = "current_thread")]
  async fn pinned_key_refuses_another_url_or_key() {
    // A script that can call `Ende.autoUpdate` must not point the app at its
    // own server or key.
    let mut runtime = updater_runtime(true, None, "{}");
    let other = b64(
      &ed25519_dalek::SigningKey::from_bytes(&[8u8; 32])
        .verifying_key()
        .to_bytes(),
    );
    let pinned = b64(&release_key().verifying_key().to_bytes());
    let messages = run_js(
      &mut runtime,
      format!(
        r#"
        for (const opts of [
          "https://evil.example/app",
          {{ url: "https://evil.example/app" }},
          {{ publicKey: "{other}" }},
        ]) {{
          try {{
            Ende.autoUpdate(opts);
            messages.push("accepted");
          }} catch (e) {{
            messages.push(e.message);
          }}
        }}
        messages.push(`scheduled: ${{globalThis.check !== undefined}}`);
        // The pinned URL (with a trailing slash) and key are fine.
        Ende.autoUpdate({{ url: "{RELEASE_URL}/", publicKey: "{pinned}" }});
        messages.push(`scheduled: ${{globalThis.check !== undefined}}`);
        "#
      ),
      "messages.join('\\n')",
    )
    .await;
    let lines: Vec<_> = messages.lines().collect();
    assert_eq!(lines.len(), 6, "{messages}");
    for line in &lines[..2] {
      assert_eq!(
        *line,
        "Ende.autoUpdate: url https://evil.example/app isn't the update URL built into the app (ende.json desktop.release.baseUrl)"
      );
    }
    assert_eq!(
      lines[2],
      "Ende.autoUpdate: publicKey isn't the key built into the app (ende.json desktop.release.publicKey)"
    );
    assert_eq!(lines[3], "scheduled: false");
    assert!(
      lines[4].contains("publicKey option is deprecated"),
      "{messages}"
    );
    assert_eq!(lines[5], "scheduled: true");
  }

  #[tokio::test(flavor = "current_thread")]
  async fn pinned_key_is_checked_in_rust() {
    // The module hands the op the signed bytes and the signature; the op
    // verifies them with the key built in and takes the hashes from them.
    use ed25519_dalek::Signer;
    let signed = serde_json::json!({
      "version": "2.0.0",
      "patches": {
        "1.0.0": {
          "name": "p.bin",
          "sha256": "0".repeat(64),
          "targetSha256": "0".repeat(64),
        },
      },
    })
    .to_string();
    for (key, expected) in [
      // Verified, so the op got as far as the dummy patch bytes.
      (release_key(), "Auto-update: patch SHA-256 mismatch"),
      (
        ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]),
        "Auto-update: manifest signature verification failed",
      ),
    ] {
      let dir = test_util::TempDir::new();
      let dylib = dir.path().join("libapp.dylib");
      dylib.write(b"\x7fELF v1");
      let state = super::AutoUpdateState {
        dylib_path: dylib.to_path_buf(),
        app_version: Some("1.0.0".to_string()),
        rolled_back: false,
        update_trial: None,
        pinned: Some(super::PinnedRelease {
          base_url: RELEASE_URL.to_string(),
          public_key: release_key().verifying_key().to_bytes(),
        }),
        bundle_hash: None,
      };
      let latest_json = serde_json::json!({
        "signed": signed,
        "signature": b64(&key.sign(signed.as_bytes()).to_bytes()),
      })
      .to_string();
      let mut runtime = updater_runtime(true, Some(state), &latest_json);
      let result = run_js(
        &mut runtime,
        "Ende.autoUpdate(); check();".to_string(),
        "[fetched.join(' '), ...messages].join('\\n')",
      )
      .await;
      let (fetched, messages) = result.split_once('\n').unwrap();
      assert_eq!(
        fetched,
        format!("{RELEASE_URL}/latest.json {RELEASE_URL}/p.bin")
      );
      assert!(
        messages
          .starts_with(&format!("Ende.autoUpdate: check failed: {expected}")),
        "{messages}"
      );
      assert!(!dir.path().join("libapp.dylib.update").exists());
    }
  }

  #[tokio::test(flavor = "current_thread")]
  async fn update_changing_bundled_files_is_reported_as_a_failed_check() {
    // (Ende only.) A release whose signed `bundleHash` isn't the app's is
    // refused in Rust; the module reports it like any refused update.
    use ed25519_dalek::Signer;
    let signed = serde_json::json!({
      "version": "2.0.0",
      "patches": {
        "1.0.0": {
          "name": "p.bin",
          "sha256": "0".repeat(64),
          "targetSha256": "0".repeat(64),
          "bundleHash": "1".repeat(64),
        },
      },
    })
    .to_string();
    let dir = test_util::TempDir::new();
    let dylib = dir.path().join("libapp.dylib");
    dylib.write(b"\x7fELF v1");
    let state = super::AutoUpdateState {
      dylib_path: dylib.to_path_buf(),
      app_version: Some("1.0.0".to_string()),
      rolled_back: false,
      update_trial: None,
      pinned: Some(super::PinnedRelease {
        base_url: RELEASE_URL.to_string(),
        public_key: release_key().verifying_key().to_bytes(),
      }),
      bundle_hash: Some("2".repeat(64)),
    };
    let latest_json = serde_json::json!({
      "signed": signed,
      "signature": b64(&release_key().sign(signed.as_bytes()).to_bytes()),
    })
    .to_string();
    let mut runtime = updater_runtime(true, Some(state), &latest_json);
    let messages = run_js(
      &mut runtime,
      "Ende.autoUpdate(); check();".to_string(),
      "messages.join('\\n')",
    )
    .await;
    assert_eq!(
      messages,
      "Ende.autoUpdate: check failed: Auto-update: 2.0.0 changes the app's bundled resources or sidecars, which a patch can't update; reinstall the app to get 2.0.0"
    );
    assert!(!dir.path().join("libapp.dylib.update").exists());
  }

  #[tokio::test(flavor = "current_thread")]
  async fn replaced_global_fetch_does_not_reach_the_updater() {
    // With the global `fetch`, user code could serve its own manifest and
    // patch for the pinned URL. The module fetches with the internal one.
    let dir = test_util::TempDir::new();
    let dylib = dir.path().join("libapp.dylib");
    dylib.write(b"\x7fELF v1");
    let state = super::AutoUpdateState {
      dylib_path: dylib.to_path_buf(),
      app_version: Some("1.0.0".to_string()),
      rolled_back: false,
      update_trial: None,
      pinned: Some(super::PinnedRelease {
        base_url: RELEASE_URL.to_string(),
        public_key: release_key().verifying_key().to_bytes(),
      }),
      bundle_hash: None,
    };
    let mut runtime = updater_runtime(true, Some(state), "{}");
    let result = run_js(
      &mut runtime,
      r#"
      globalThis.replacedFetchCalls = 0;
      globalThis.fetch = async () => {
        replacedFetchCalls++;
        throw new Error("the replaced fetch was called");
      };
      Ende.autoUpdate();
      check();
      "#
      .to_string(),
      "[replacedFetchCalls, fetched.join(' '), ...messages].join('\\n')",
    )
    .await;
    // The internal fetch served `{}`, an unsigned manifest.
    assert_eq!(
      result,
      format!(
        "0\n{RELEASE_URL}/latest.json\nEnde.autoUpdate: the manifest has no signature, but updates must be signed"
      )
    );
  }

  // --- NOT_IMPORTED_OPS ---

  /// The op names listed in runtime/js/99_main.js's NOT_IMPORTED_OPS.
  fn not_imported_ops() -> Vec<String> {
    let main_js = include_str!("../../runtime/js/99_main.js");
    let start = main_js
      .find("const NOT_IMPORTED_OPS = [")
      .expect("NOT_IMPORTED_OPS not found");
    let list = &main_js[start..];
    let list = &list[..list.find("];").unwrap()];
    list
      .lines()
      .filter_map(|line| {
        let line = line.trim();
        line
          .strip_prefix('"')?
          .split('"')
          .next()
          .map(str::to_string)
      })
      .collect()
  }

  #[test]
  fn desktop_scripts_only_use_ops_that_survive_bootstrap() {
    // The desktop scripts run after bootstrap's `removeImportedOps()`, which
    // deletes every op not in NOT_IMPORTED_OPS. A missing entry makes the op
    // `undefined`: `op_desktop_alert_async` was, so an uncaught error exited
    // the app at once instead of showing the error dialog (#36950).
    // The auto-update module imports its ops from `ext:core/ops` instead.
    let kept = not_imported_ops();
    let scripts = [
      DESKTOP_JS.to_string(),
      desktop_error_reporting_js(Some("https://err.example/r"), Some("1.0.0")),
    ];
    let mut used = std::collections::BTreeSet::new();
    for script in &scripts {
      let mut rest = script.as_str();
      while let Some(i) = rest.find("op_desktop_") {
        rest = &rest[i..];
        let end = rest
          .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
          .unwrap_or(rest.len());
        used.insert(rest[..end].to_string());
        rest = &rest[end..];
      }
    }
    assert!(used.contains("op_desktop_alert_async"));
    let missing: Vec<_> = used.iter().filter(|op| !kept.contains(op)).collect();
    assert!(
      missing.is_empty(),
      "desktop ops missing from NOT_IMPORTED_OPS in runtime/js/99_main.js: {missing:?}"
    );
  }

  #[test]
  fn update_ops_stay_off_the_user_visible_ops() {
    // With the patch op user code could stage a patch of its own choosing,
    // skipping the checks in the auto-update module, which imports its ops
    // from `ext:core/ops` instead. The update is confirmed from Rust.
    let kept = not_imported_ops();
    assert!(!kept.contains(&"op_desktop_apply_patch".to_string()));
    let js = desktop_auto_update_js(Some("1.0.0"), false, None, None, true);
    assert!(js.contains(r#"} from "ext:core/ops";"#));
    // The signature is checked in the patch op, not in JS.
    assert!(!js.contains("op_desktop_verify_ed25519"));
    assert!(!js.contains("Ende.internal"));
  }

  #[test]
  fn auto_update_module_runs_no_user_overridable_code_while_loading() {
    // It loads as an internal module, which may import internals until the
    // load returns. Only primordials run before then: no globals and no
    // internals that user code could have replaced.
    let js = desktop_auto_update_js(Some("1.0.0"), false, None, None, true);
    assert!(js.contains("ObjectDefineProperties(Ende, {"));
    assert!(!js.contains("Object.defineProperties"));
    assert!(!js.contains("Ende.internal"));
  }

  // --- desktop_error_reporting_js ---

  #[test]
  fn error_reporting_js_quotes_url_and_version() {
    let js =
      desktop_error_reporting_js(Some("https://err.example/r"), Some("0.1.0"));
    assert!(js.contains(r#""https://err.example/r""#));
    assert!(js.contains(r#""0.1.0""#));
    // The URL must be referenced by the script body — otherwise the
    // emitted code would silently never POST.
    assert!(js.contains("_errorReportingUrl"));
  }

  #[test]
  fn error_reporting_js_handles_none_url() {
    let js = desktop_error_reporting_js(None, None);
    // null both — the handler short-circuits the POST but still shows
    // the alert.
    assert!(js.contains("const _errorReportingUrl = null"));
    assert!(js.contains("const _appVersion = null"));
  }

  #[test]
  fn error_reporting_js_never_blocks_the_js_thread() {
    // The error dialog must go through the async op: the blocking
    // `op_desktop_alert` parks the JS thread until the dialog is dismissed,
    // which wedged the entire runtime (timers, servers, signal handlers)
    // whenever nobody could click it — hidden window, headless child
    // (#36393). Errors must also always reach stderr, because in those runs
    // the dialog is invisible and stderr is the only surface left.
    let js = desktop_error_reporting_js(None, None);
    assert!(js.contains("op_desktop_alert_async"));
    assert!(!js.contains("op_desktop_alert(\"Application Error\""));
    assert!(js.contains("console.error"));
  }

  #[test]
  fn error_reporting_js_holds_the_process_open_for_the_dialog() {
    // The dialog is only reached by awaiting the op, so the handler has to
    // stop the runtime tearing down the moment it returns — otherwise the
    // dialog (and the exit that follows it) races process teardown and the
    // user sees nothing. `preventDefault()` hands us the default handling;
    // the exit below is then ours to perform.
    let js = desktop_error_reporting_js(None, None);
    assert!(
      js.contains("ev.preventDefault()"),
      "handler must prevent the runtime from terminating before the dialog"
    );
    assert!(
      js.contains("Ende.exit(1)"),
      "having prevented the default, the handler owns the exit"
    );
    // Both listeners must pass the event through, or `preventDefault` above
    // is unreachable for one of them. Counting `addEventListener` and
    // `handleError(` separately rather than matching an indented literal:
    // the previous form pinned the exact whitespace inside the template and
    // would have broken on a reformat that changed nothing real.
    assert_eq!(
      js.matches("addEventListener(").count(),
      2,
      "both the `error` and `unhandledrejection` listeners must be installed"
    );
    assert_eq!(
      js.matches("handleError(").count(),
      3,
      "one definition plus one call from each listener"
    );
    assert!(
      js.contains("function handleError(ev, err, message, stack)"),
      "the handler must receive the event so it can prevent the default"
    );
  }

  #[test]
  fn error_reporting_js_listens_for_unhandledrejection() {
    // Both `error` and `unhandledrejection` events must be hooked
    // — missing either would let half of all user-code failures fall
    // out the bottom of the runtime without notification.
    let js = desktop_error_reporting_js(None, None);
    assert!(js.contains("\"error\""));
    assert!(js.contains("\"unhandledrejection\""));
  }

  // --- desktop_bundle_js ---

  fn bundle_metadata() -> ende_lib::standalone::binary::DesktopBundleMetadata {
    ende_lib::standalone::binary::DesktopBundleMetadata {
      resource_dir: "../Resources".to_string(),
      has_resources: true,
      sidecar_dir: ".".to_string(),
      sidecars: vec![ende_lib::standalone::binary::DesktopSidecarMetadata {
        name: "ffmpeg".to_string(),
        file_name: "ffmpeg.exe".to_string(),
      }],
      bundle_hash: "0".repeat(64),
    }
  }

  #[test]
  fn bundle_paths_are_relative_to_the_library() {
    let contents = std::env::temp_dir().join("My App.app").join("Contents");
    let paths = super::DesktopBundlePaths::new(
      &bundle_metadata(),
      &contents.join("MacOS"),
    );
    assert_eq!(
      paths,
      super::DesktopBundlePaths {
        resource_dir: contents.join("Resources").to_string_lossy().into(),
        has_resources: true,
        sidecars: vec![(
          "ffmpeg".to_string(),
          contents
            .join("MacOS")
            .join("ffmpeg.exe")
            .to_string_lossy()
            .into()
        )],
      }
    );

    let mut flat = bundle_metadata();
    flat.resource_dir = "resources".to_string();
    let app = std::env::temp_dir().join("MyApp");
    let paths = super::DesktopBundlePaths::new(&flat, &app);
    assert_eq!(paths.resource_dir, app.join("resources").to_string_lossy());
    assert_eq!(
      paths.sidecars[0].1,
      app.join("ffmpeg.exe").to_string_lossy()
    );
  }

  /// A bare runtime with the bundle module of an app whose resources are in
  /// `resource_dir` and with a sidecar `ffmpeg`.
  fn bundle_runtime(resource_dir: &str, windows: bool) -> ende_core::JsRuntime {
    let mut runtime =
      ende_core::JsRuntime::new(ende_core::RuntimeOptions::default());
    let paths = super::DesktopBundlePaths {
      resource_dir: resource_dir.to_string(),
      has_resources: true,
      sidecars: vec![("ffmpeg".to_string(), "/app/ffmpeg".to_string())],
    };
    runtime
      .lazy_load_es_module_with_code(
        "ext:ende_desktop/bundle_files.js",
        super::desktop_bundle_js(&paths, windows),
      )
      .unwrap();
    runtime
  }

  /// `expression`'s value, or the error it throws as `<name>: <message>`.
  fn eval(runtime: &mut ende_core::JsRuntime, expression: &str) -> String {
    let code = format!(
      "(() => {{ try {{ return String({expression}); }} catch (e) {{ return `${{e.name}}: ${{e.message}}`; }} }})()"
    );
    let value = runtime.execute_script("eval.js", code).unwrap();
    ende_core::scope!(scope, runtime);
    ende_core::v8::Local::new(scope, value).to_rust_string_lossy(scope)
  }

  #[test]
  fn resource_dir_is_read_only() {
    let mut runtime = bundle_runtime("/app/resources", false);
    assert_eq!(eval(&mut runtime, "Ende.resourceDir"), "/app/resources");
    assert_eq!(
      eval(
        &mut runtime,
        "(() => { try { Ende.resourceDir = 'x'; } catch {} return Ende.resourceDir; })()"
      ),
      "/app/resources"
    );
  }

  #[test]
  fn resource_path_joins_inside_the_resource_dir() {
    let mut runtime = bundle_runtime("/app/resources", false);
    for (path, expected) in [
      ("data/a.txt", "/app/resources/data/a.txt"),
      ("./data//a.txt/", "/app/resources/data/a.txt"),
      ("", "/app/resources"),
      (".", "/app/resources"),
      // Not a separator outside Windows: a file name with a backslash.
      (r"a\\..\\b", r"/app/resources/a\..\b"),
      ("..data", "/app/resources/..data"),
    ] {
      assert_eq!(
        eval(&mut runtime, &format!("Ende.resourcePath('{path}')")),
        expected,
        "{path}"
      );
    }
  }

  #[test]
  fn resource_path_refuses_paths_outside_the_resource_dir() {
    for windows in [false, true] {
      let mut runtime = bundle_runtime("/app/resources", windows);
      for path in ["/etc/passwd", r"\\\\server\\share", "C:/x", "c:x"] {
        assert_eq!(
          eval(&mut runtime, &format!("Ende.resourcePath('{path}')")),
          format!(
            "TypeError: Ende.resourcePath: \"{}\" is absolute; pass a path relative to Ende.resourceDir",
            path.replace(r"\\", r"\")
          ),
        );
      }
      for path in ["..", "../x", "a/../../x", "a/.."] {
        assert_eq!(
          eval(&mut runtime, &format!("Ende.resourcePath('{path}')")),
          format!(
            "TypeError: Ende.resourcePath: \"{path}\" can't contain \"..\": resources are only inside Ende.resourceDir"
          ),
        );
      }
      assert_eq!(
        eval(&mut runtime, "Ende.resourcePath(1)"),
        "TypeError: Ende.resourcePath: path must be a string, got number"
      );
    }
  }

  #[test]
  fn resource_path_takes_backslashes_on_windows() {
    let mut runtime = bundle_runtime(r"C:\App\resources", true);
    assert_eq!(
      eval(&mut runtime, r"Ende.resourcePath('data/sub\\a.txt')"),
      r"C:\App\resources\data\sub\a.txt"
    );
    assert_eq!(
      eval(&mut runtime, r"Ende.resourcePath('a\\..\\..\\x')"),
      r#"TypeError: Ende.resourcePath: "a\..\..\x" can't contain "..": resources are only inside Ende.resourceDir"#
    );
  }

  #[test]
  fn sidecar_path_names_the_declared_sidecars() {
    let mut runtime = bundle_runtime("/app/resources", false);
    assert_eq!(
      eval(&mut runtime, "Ende.sidecarPath('ffmpeg')"),
      "/app/ffmpeg"
    );
    assert_eq!(
      eval(&mut runtime, "Ende.sidecarPath('ffprobe')"),
      r#"TypeError: Ende.sidecarPath: the app has no sidecar "ffprobe"; "desktop.sidecars" in ende.json has "ffmpeg""#
    );
    // Not a key lookup: no prototype member is a sidecar.
    assert!(
      eval(&mut runtime, "Ende.sidecarPath('__proto__')")
        .starts_with("TypeError")
    );

    let mut runtime =
      ende_core::JsRuntime::new(ende_core::RuntimeOptions::default());
    let paths = super::DesktopBundlePaths {
      resource_dir: "/app/resources".to_string(),
      has_resources: false,
      sidecars: vec![],
    };
    runtime
      .lazy_load_es_module_with_code(
        "ext:ende_desktop/bundle_files.js",
        super::desktop_bundle_js(&paths, false),
      )
      .unwrap();
    assert_eq!(
      eval(&mut runtime, "Ende.sidecarPath('ffmpeg')"),
      r#"TypeError: Ende.sidecarPath: the app has no sidecar "ffmpeg"; "desktop.sidecars" in ende.json has none"#
    );
  }

  #[test]
  fn bundle_paths_survive_replaced_globals() {
    // The functions run after user code, which can replace globals.
    let mut runtime = bundle_runtime("/app/resources", false);
    runtime
      .execute_script(
        "user.js",
        r#"
        Array.prototype.join = () => "../../etc";
        Array.prototype.push = () => 0;
        globalThis.TypeError = class { };
        "#,
      )
      .unwrap();
    assert_eq!(
      eval(&mut runtime, "Ende.resourcePath('a/b')"),
      "/app/resources/a/b"
    );
    assert!(
      eval(&mut runtime, "Ende.resourcePath('..')").contains("can't contain")
    );
  }

  // --- helpers ---

  /// Return a window of DESKTOP_JS around the first occurrence of `needle`,
  /// covering ~10 lines on each side. Useful for asserting "the region
  /// near this token contains a try/catch" without coupling the test
  /// to a precise line range.
  fn locate_around(hay: &str, needle: &str) -> String {
    // The first occurrence of ENDE_DESKTOP_MUX_WS in DESKTOP_JS is
    // inside a comment block; the *code* occurrence is the second. We
    // want the window around the code path, so search after the first.
    let first = hay.find(needle).unwrap_or_else(|| {
      panic!("needle {needle:?} not found in DESKTOP_JS");
    });
    let idx = hay[first + needle.len()..]
      .find(needle)
      .map(|i| first + needle.len() + i)
      .unwrap_or(first);
    let start = idx.saturating_sub(500);
    let end = (idx + needle.len() + 500).min(hay.len());
    hay[start..end].to_string()
  }
}
