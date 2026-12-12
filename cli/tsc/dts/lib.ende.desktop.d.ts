// Copyright 2018-2026 the Deno authors. MIT license.

/// <reference lib="ende.ns" />
/// <reference lib="ende.window" />
/// <reference lib="ende.shared_globals" />
/// <reference lib="ende.webstorage" />
/// <reference lib="esnext" />
/// <reference lib="ende.cache" />
/// <reference lib="es2022.intl" />

/** Options for constructing a {@linkcode UIEvent}.
 *
 * @category Events
 */
interface UIEventInit extends EventInit {
  detail?: number;
  view?: null;
}

/** A user interface event: the base class of {@linkcode FocusEvent},
 * {@linkcode KeyboardEvent} and {@linkcode MouseEvent}. `view` is always
 * `null`.
 *
 * @category Events
 */
declare class UIEvent extends Event {
  constructor(type: string, init?: UIEventInit);
  readonly detail: number;
  readonly view: null;
}

/** Options for constructing a {@linkcode FocusEvent}.
 *
 * @category Events
 */
interface FocusEventInit extends UIEventInit {
  relatedTarget?: EventTarget | null;
}

/** Fired when a window gains or loses focus, as the `focus` and `blur` events
 * of {@linkcode Ende.BrowserWindow}.
 *
 * @category Events
 */
declare class FocusEvent extends UIEvent {
  constructor(type: string, init?: FocusEventInit);
  readonly relatedTarget: EventTarget | null;
}

/** Options for constructing a {@linkcode KeyboardEvent}.
 *
 * @category Events
 */
interface KeyboardEventInit extends UIEventInit {
  key?: string;
  code?: string;
  location?: number;
  ctrlKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
  repeat?: boolean;
  isComposing?: boolean;
}

/** Fired when a key is pressed or released, as the `keydown` and `keyup` events
 * of {@linkcode Ende.BrowserWindow}.
 *
 * @category Events
 */
declare class KeyboardEvent extends UIEvent {
  constructor(type: string, init?: KeyboardEventInit);
  static readonly DOM_KEY_LOCATION_STANDARD: 0;
  static readonly DOM_KEY_LOCATION_LEFT: 1;
  static readonly DOM_KEY_LOCATION_RIGHT: 2;
  static readonly DOM_KEY_LOCATION_NUMPAD: 3;
  readonly DOM_KEY_LOCATION_STANDARD: 0;
  readonly DOM_KEY_LOCATION_LEFT: 1;
  readonly DOM_KEY_LOCATION_RIGHT: 2;
  readonly DOM_KEY_LOCATION_NUMPAD: 3;
  readonly key: string;
  readonly code: string;
  readonly location: number;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  readonly repeat: boolean;
  readonly isComposing: boolean;
  getModifierState(key: string): boolean;
}

/** Options for constructing a {@linkcode MouseEvent}.
 *
 * @category Events
 */
interface MouseEventInit extends UIEventInit {
  button?: number;
  clientX?: number;
  clientY?: number;
  ctrlKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
}

/** Fired for mouse buttons, clicks and pointer movement in an
 * {@linkcode Ende.BrowserWindow}, and for clicks on an {@linkcode Ende.Tray}
 * icon. `screenX` and `screenY` hold the same window-relative values as
 * `clientX` and `clientY`.
 *
 * @category Events
 */
declare class MouseEvent extends UIEvent {
  constructor(type: string, init?: MouseEventInit);
  readonly button: number;
  readonly clientX: number;
  readonly clientY: number;
  readonly screenX: number;
  readonly screenY: number;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  getModifierState(key: string): boolean;
}

/** Options for constructing a {@linkcode WheelEvent}.
 *
 * @category Events
 */
interface WheelEventInit extends MouseEventInit {
  deltaX?: number;
  deltaY?: number;
  deltaZ?: number;
  deltaMode?: number;
}

/** Fired when the user scrolls with a mouse wheel or trackpad, as the `wheel`
 * event of {@linkcode Ende.BrowserWindow}.
 *
 * @category Events
 */
declare class WheelEvent extends MouseEvent {
  constructor(type: string, init?: WheelEventInit);
  static readonly DOM_DELTA_PIXEL: 0;
  static readonly DOM_DELTA_LINE: 1;
  static readonly DOM_DELTA_PAGE: 2;
  readonly DOM_DELTA_PIXEL: 0;
  readonly DOM_DELTA_LINE: 1;
  readonly DOM_DELTA_PAGE: 2;
  readonly deltaX: number;
  readonly deltaY: number;
  readonly deltaZ: number;
  readonly deltaMode: number;
}

/** Whether the user allows the app to show notifications. `"default"` means the
 * user hasn't decided yet.
 *
 * @category Platform
 */
type NotificationPermission = "default" | "denied" | "granted";
/** The text direction of a notification.
 *
 * @category Platform
 */
type NotificationDirection = "auto" | "ltr" | "rtl";

/** Options for constructing a {@linkcode Notification}.
 *
 * @category Platform
 */
interface NotificationOptions {
  body?: string;
  data?: any;
  dir?: NotificationDirection;
  icon?: string;
  lang?: string;
  badge?: string;
  requireInteraction?: boolean;
  silent?: boolean | null;
  tag?: string;
}

/** The deprecated callback of {@linkcode Notification.requestPermission}.
 * Receives the resulting permission.
 *
 * @category Platform
 */
interface NotificationPermissionCallback {
  (permission: NotificationPermission): void;
}

/** Events a {@linkcode Notification} fires, by type.
 *
 * @category Platform
 */
interface NotificationEventMap {
  click: Event;
  close: Event;
  error: Event;
  show: Event;
}

/** A notification shown by the operating system. Only available in apps
 * compiled with `ende desktop`.
 *
 * @category Platform
 */
interface Notification extends EventTarget {
  readonly title: string;
  readonly body: string;
  readonly data: any;
  readonly dir: NotificationDirection;
  readonly icon: string;
  readonly lang: string;
  readonly badge: string;
  readonly tag: string;
  readonly silent: boolean | null;
  readonly requireInteraction: boolean;

  onclick: ((this: Notification, ev: Event) => any) | null;
  onclose: ((this: Notification, ev: Event) => any) | null;
  onerror: ((this: Notification, ev: Event) => any) | null;
  onshow: ((this: Notification, ev: Event) => any) | null;

  close(): void;

  addEventListener<K extends keyof NotificationEventMap>(
    type: K,
    listener: (this: Notification, ev: NotificationEventMap[K]) => any,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof NotificationEventMap>(
    type: K,
    listener: (this: Notification, ev: NotificationEventMap[K]) => any,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject,
    options?: boolean | EventListenerOptions,
  ): void;
}

/** Web Notifications API.
 *
 * Construct a notification to display it. Only available in apps
 * compiled with `ende desktop`.
 *
 * Notification permission is checked against the OS (e.g. macOS User
 * Notifications). {@linkcode Notification.permission} reports the
 * cached result of the most recent query/request, and
 * {@linkcode Notification.requestPermission} triggers a system prompt
 * if the user has not yet decided.
 *
 * The Web Notifications API specifies `icon` as a URL string. The
 * desktop runtime can only resolve `data:` URLs synchronously; other
 * URL schemes are accepted (the value round-trips through the
 * {@linkcode Notification.icon} property) but the OS notification is
 * shown without an icon.
 *
 * @category Platform
 */
declare var Notification: {
  prototype: Notification;
  new (title: string, options?: NotificationOptions): Notification;
  readonly permission: NotificationPermission;
  readonly maxActions: number;
  requestPermission(
    deprecatedCallback?: NotificationPermissionCallback,
  ): Promise<NotificationPermission>;
};

/** Permissions API state value. Mirrors the Web Permissions API.
 *
 * @category Permissions
 */
type PermissionState = "granted" | "denied" | "prompt";

/** Events a {@linkcode PermissionStatus} fires, by type.
 *
 * @category Permissions
 */
interface PermissionStatusEventMap {
  change: Event;
}

/** The state of a permission, as resolved by {@linkcode Permissions.query}. The
 * desktop runtime never fires `change` events.
 *
 * @category Permissions
 */
interface PermissionStatus extends EventTarget {
  readonly name: string;
  readonly state: PermissionState;
  onchange: ((this: PermissionStatus, ev: Event) => any) | null;

  addEventListener<K extends keyof PermissionStatusEventMap>(
    type: K,
    listener: (
      this: PermissionStatus,
      ev: PermissionStatusEventMap[K],
    ) => any,
    options?: boolean | AddEventListenerOptions,
  ): void;
  addEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject,
    options?: boolean | AddEventListenerOptions,
  ): void;
  removeEventListener<K extends keyof PermissionStatusEventMap>(
    type: K,
    listener: (
      this: PermissionStatus,
      ev: PermissionStatusEventMap[K],
    ) => any,
    options?: boolean | EventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: EventListenerOrEventListenerObject,
    options?: boolean | EventListenerOptions,
  ): void;
}

/** `PermissionStatus` has no constructor: instances come from
 * {@linkcode Permissions.query}.
 *
 * @category Permissions
 */
declare var PermissionStatus: {
  prototype: PermissionStatus;
};

/** Names the permission to look up with {@linkcode Permissions.query}.
 *
 * @category Permissions
 */
interface PermissionDescriptor {
  name: string;
}

/** Looks up permission states; available as `navigator.permissions` in apps
 * compiled with `ende desktop`. Only `"notifications"` is answered by the
 * operating system; any other name resolves to `"denied"`.
 *
 * @category Permissions
 */
interface Permissions {
  query(descriptor: PermissionDescriptor): Promise<PermissionStatus>;
}

/** `Permissions` has no constructor: the only instance is
 * {@linkcode Navigator.permissions}.
 *
 * @category Permissions
 */
declare var Permissions: {
  prototype: Permissions;
};

/** Read from and write plain text to the system clipboard. A subset of the
 * web [Clipboard API](https://developer.mozilla.org/en-US/docs/Web/API/Clipboard);
 * only the text methods are backed by `ende desktop`.
 *
 * @category Platform
 */
interface Clipboard extends EventTarget {
  /** Resolve with the clipboard's text content, or an empty string when the
   * clipboard is empty or holds no text.
   *
   * Rejects if the clipboard doesn't respond — on Linux the read is serviced
   * by whichever application owns the selection, so an unresponsive one
   * fails rather than resolving to an empty string it can't be told apart
   * from. */
  readText(): Promise<string>;
  /** Replace the clipboard's content with `data`. An empty string clears the
   * clipboard.
   *
   * Resolving means the write completed; it rejects if the clipboard doesn't
   * respond. */
  writeText(data: string): Promise<void>;
}

/** `Clipboard` has no constructor: the only instance is
 * {@linkcode Navigator.clipboard}.
 *
 * @category Platform
 */
declare var Clipboard: {
  prototype: Clipboard;
};

/** Extends the {@linkcode Navigator} provided by `ende.window` with the
 * Permissions and Clipboard API surface available to `ende desktop` apps.
 *
 * @category Platform
 */
interface Navigator {
  readonly permissions: Permissions;
  readonly clipboard: Clipboard;
}

declare namespace Ende {
  export {}; // stop default export type behavior

  /** The application version read from `ende.json` at compile time, or
   * `null` if no version was configured. Only available in apps compiled
   * with `ende desktop`.
   *
   * @category Desktop */
  export const desktopVersion: string | null;

  /** The absolute path of the folder holding the files `desktop.resources`
   * in `ende.json` bundles with the app: `Contents/Resources` in a macOS
   * app, `resources` next to the app's executable on Windows and Linux.
   * Set even when the app has no resources. The app can read the folder
   * without a `--allow-read` grant when it has resources. Only available in
   * apps compiled with `ende desktop`.
   *
   * @category Desktop */
  export const resourceDir: string;

  /** The absolute path of the resource at `path`, which is relative to
   * {@linkcode Ende.resourceDir} and separated with `/` (or `\` on
   * Windows).
   *
   * Throws a `TypeError` when `path` is absolute (starts with `/` or `\`,
   * or a drive letter such as `C:`) or has a `..` component. Only available
   * in apps compiled with `ende desktop`.
   *
   * ```ts
   * const config = await Ende.readTextFile(
   *   Ende.resourcePath("config/defaults.json"),
   * );
   * ```
   *
   * @category Desktop */
  export function resourcePath(path: string): string;

  /** The absolute path of the sidecar `name` from `desktop.sidecars` in
   * `ende.json`. Running it needs the run permission `sidecar:<name>`
   * (`--allow-run=sidecar:<name>` when building), which covers exactly this
   * path.
   *
   * Throws a `TypeError` naming the app's sidecars when it has none called
   * `name`. Only available in apps compiled with `ende desktop`.
   *
   * ```ts
   * const output = await new Ende.Command(Ende.sidecarPath("ffmpeg"), {
   *   args: ["-version"],
   * }).output();
   * ```
   *
   * @category Desktop */
  export function sidecarPath(name: string): string;

  /** Options for {@linkcode Ende.autoUpdate}.
   *
   * @category Desktop */
  export interface AutoUpdateOptions {
    /** Base URL of the release server hosting `latest.json` and patch
     * files. Defaults to `desktop.release.baseUrl` from `ende.json` when
     * configured; required otherwise.
     *
     * Must be an `https:` URL — non-HTTPS URLs are refused. When the app
     * was built with `desktop.release.publicKey`, the URL is pinned to
     * `desktop.release.baseUrl`: any other URL throws. */
    url?: string;
    /** Poll interval in milliseconds. If omitted, only a single check is
     * performed ~1s after the call; pass an interval to keep checking for
     * the lifetime of the process. */
    interval?: number;
    /** Base64-encoded 32-byte Ed25519 public key used to verify the
     * release manifest.
     *
     * @deprecated Set `desktop.release.publicKey` in `ende.json` instead.
     * The key is then built into the app, and an update is staged only if
     * its manifest is signed with the built-in key and offers a newer
     * version than the running one, whatever the app's code passes here.
     * With a key built in, a `url` other than `desktop.release.baseUrl` or a
     * different `publicKey` throws; the same key only logs a warning.
     *
     * Use one key per app: with a key shared across apps, one app's signed
     * patch can be served to another. To rotate the key, ship the new one in
     * a signed update. If that update fails its trial launch, the app rolls
     * back to the old build and its old key, so the release host must keep
     * signing with the old key until the new build is confirmed.
     *
     * A signed `latest.json` carries a top-level `signature` (base64
     * Ed25519 signature) over a `signed` field holding the manifest JSON
     * as a string. The signature is verified before the patch is staged,
     * and only the contents of the verified `signed` payload are trusted.
     * A manifest that is unsigned or fails verification is rejected.
     *
     * Without a key, update integrity rests solely on TLS and the
     * per-patch SHA-256 in the manifest, and this option only protects
     * against a tampered manifest, not against code in the app that calls
     * `autoUpdate` with its own URL and key. */
    publicKey?: string;
    /** Called once an update has been downloaded, verified, and staged for
     * the next launch. Receives the version string being staged. */
    onUpdateReady?: (version: string) => void;
    /** Called if an update failed to start and was automatically rolled
     * back to the prior version. Receives a human-readable reason. */
    onRollback?: (reason: string) => void;
  }

  /** Start checking a release server for over-the-air updates.
   *
   * Updates are delivered as binary diffs against the app's native
   * library, so only the bytes that changed between versions are
   * downloaded. On each check, the manifest at `<url>/latest.json` is
   * fetched and its `version` compared against {@linkcode
   * Ende.desktopVersion}:
   *
   * - If the app was built with `desktop.release.publicKey` (or
   *   `publicKey` is passed), the manifest signature is verified and an
   *   unsigned or invalid manifest is rejected, as is one whose version the
   *   app can't order against its own: both must be ChronVer
   *   (`YYYY.MM.DD[.N]`) or both semver.
   * - A manifest for an older version than the running one is rejected,
   *   signed or not, whenever the two versions use the same scheme. The
   *   same version does nothing.
   * - If the manifest advertises a newer version and lists a patch from
   *   the currently running version (under `patches[<currentVersion>]`,
   *   as `{ name, sha256, targetSha256 }`), that patch is downloaded and
   *   checked against `sha256`. It is applied to the installed library, and
   *   the result must match `targetSha256`, the SHA-256 of the new
   *   version's native library (the file the patch was made to produce).
   *   Only then is it staged for the next launch. An entry without
   *   `targetSha256`, as in manifests written for older Ende versions, is
   *   not used.
   * - A patch only replaces the native library. If its entry also gives
   *   `bundleHash` (the `Bundle hash` that `ende desktop` prints), it must
   *   match the app's own bundled `desktop.resources` and
   *   `desktop.sidecars`, or the update is refused and the app must be
   *   reinstalled to get the new version. (Ende only.)
   * - `onUpdateReady` is then invoked. The new version takes effect the
   *   next time the app starts.
   *
   * On the next launch, the staged update is swapped in atomically, with
   * the previous version kept as a backup, and the app restarts into it
   * right away, before any of its code runs. If the new version then fails
   * to start, the launch after that rolls back to the backup, restarts into
   * the previous version, and `onRollback` is invoked shortly after its
   * `autoUpdate` call. "Fails to start" means the process ends before the
   * main module has finished evaluating (top-level `await` included) and
   * the event loop has run once more, or the main module throws, rejects,
   * or leaves a rejection unhandled in that time. Exiting with code 0 counts
   * as a successful start. Updates are applied on macOS and Linux only.
   *
   * The release server URL may be passed directly, supplied via
   * {@linkcode AutoUpdateOptions.url}, or configured once in `ende.json`
   * under `desktop.release.baseUrl` (in which case it can be omitted).
   * A single check runs ~1s after the call; pass `interval` to keep
   * polling.
   *
   * Because updates rewrite the app's own library file in place, they only
   * apply where the running process can write to its installed files. This
   * works for self-contained, user-writable installs (a `.app` bundle or a
   * loose binary in the user's home directory, a writable AppImage next to
   * its data). It does **not** work for read-only or system-owned installs
   * — an AppImage mounted read-only, or an app installed under `/usr` from
   * an `rpm`/`deb` package owned by `root`. In those cases the write fails,
   * the failure is logged, and the update is skipped; distribute updates
   * through the system package manager instead.
   *
   * Only available in apps compiled with `ende desktop`.
   *
   * ```ts
   * // ende.json: "desktop": { "release": {
   * //   "baseUrl": "https://releases.example.com/myapp",
   * //   "publicKey": "b64EncodedEd25519PublicKey=" } }
   * Ende.autoUpdate({
   *   interval: 60 * 60 * 1000, // hourly
   *   onUpdateReady(version) {
   *     console.log(`v${version} staged; restart to apply`);
   *   },
   *   onRollback(reason) {
   *     console.warn(`update rolled back: ${reason}`);
   *   },
   * });
   * ```
   *
   * @category Desktop
   */
  export function autoUpdate(url: string): void;
  /** Start checking a release server for over-the-air updates, configured by
   * `options`. Without `options.url`, the server is `desktop.release.baseUrl`
   * from `ende.json`. Updates are checked, staged and rolled back as described
   * for the `url` overload.
   *
   * Only available in apps compiled with `ende desktop`.
   *
   * @category Desktop */
  export function autoUpdate(options?: AutoUpdateOptions): void;

  /** Options for {@linkcode BrowserWindow.openDevtools}.
   *
   * @category Desktop */
  export interface OpenDevtoolsOptions {
    /** Inspect the CEF renderer isolate. @default {true} */
    renderer?: boolean;
    /** Inspect the Ende runtime isolate. @default {true} */
    ende?: boolean;
    /** Inspect the Ende runtime isolate.
     *
     * @deprecated Use {@linkcode OpenDevtoolsOptions.ende} instead. When both
     * are given, `ende` is used. */
    deno?: boolean;
  }

  /** Options for {@linkcode BrowserWindow.printToPdf}.
   *
   * @category Desktop */
  export interface PrintToPdfOptions {
    /** Also write the PDF to this file, replacing it if it exists. The promise
     * still resolves with the same bytes.
     *
     * Requires `allow-write` permission for the path, checked the way
     * {@linkcode Ende.writeFile} checks it, before anything is rendered. A
     * relative path resolves against the current working directory. */
    path?: string;
  }

  /** Options for the {@linkcode BrowserWindow} constructor.
   *
   * @category Desktop */
  export interface BrowserWindowOptions {
    title?: string;
    /** @default {800} */
    width?: number;
    /** @default {600} */
    height?: number;
    x?: number;
    y?: number;
    /** @default {true} */
    resizable?: boolean;
    /** @default {false} */
    alwaysOnTop?: boolean;
    /** Overall window opacity as a uniform factor in the range `0`–`1`, where
     * `1` is fully opaque (the default) and `0` is fully transparent. Fades the
     * entire window — web content and native chrome alike — like CSS `opacity`.
     * This is distinct from {@linkcode transparent}, which makes the background
     * transparent while honoring the page's own per-pixel alpha. Out-of-range
     * values are clamped. Can also be changed at runtime with
     * {@linkcode BrowserWindow.setOpacity}.
     *
     * @default {1} */
    opacity?: number;
    /** Remove the title bar and standard window chrome (border, traffic
     * light / caption buttons). Set at creation time only.
     *
     * @default {false} */
    frameless?: boolean;
    /** Create the window as a floating, non-activating utility "panel": it
     * floats above normal windows and does not activate the app or steal key
     * focus from the foreground app when shown. Combined with
     * {@linkcode frameless} and {@linkcode Tray.getBounds}, this is the
     * configuration used for tray / menu-bar popovers. Set at creation time
     * only.
     *
     * @default {false} */
    noActivate?: boolean;
    transparentTitlebar?: boolean;
    /** Give the window a transparent background so the web content's own alpha
     * composites against whatever is behind the window. Any region the page
     * leaves transparent (e.g. a `transparent` root background) shows the
     * desktop through it. Often combined with {@linkcode frameless}. Distinct
     * from {@linkcode opacity}, which uniformly fades the whole window. Set at
     * creation time only.
     *
     * Supported on macOS and Linux with the system WebView; ignored on Windows
     * and with the CEF backend, which paint an opaque window background.
     *
     * @default {false} */
    transparent?: boolean;
    /** Whether the window is shown when it is created. Set `false` to keep it
     * off screen, for example to render a page and call
     * {@linkcode BrowserWindow.printToPdf} without showing it. Call
     * {@linkcode BrowserWindow.show} to reveal it later.
     *
     * The first `BrowserWindow` takes over the app's initial window, which is
     * already loading the app's page, and is hidden by this option. If the page
     * may load before your code creates that window, set
     * `desktop.initialWindow.showOnFirstLoad` to `false` in `ende.json` so it
     * never flashes on screen.
     *
     * With the CEF backend, a hidden window can appear for a moment before it
     * is hidden.
     *
     * @default {true} */
    visible?: boolean;
  }

  /** An object that crosses the webview boundary, such as one returned by
   * {@linkcode BrowserWindow.executeJs}.
   *
   * @category Desktop */
  export interface BrowserWindowObject {
    [key: string]: BrowserWindowValue;
  }

  /** A value that crosses the webview boundary, such as the result of
   * {@linkcode BrowserWindow.executeJs}.
   *
   * @category Desktop */
  export type BrowserWindowValue =
    | null
    | boolean
    | number
    | string
    | BrowserWindowObject
    | BrowserWindowValue[]
    | Uint8Array;

  /** The leaf types that survive the trip across the webview boundary.
   *
   * @category Desktop */
  export type BrowserWindowLeaf =
    | null
    | undefined
    | void
    | boolean
    | number
    | string
    | Uint8Array;

  /** Maps `T` to itself if every value it can hold survives the trip across
   * the webview boundary, and to `never` at the first member that does not.
   * `T` is serializable when `[T] extends [BrowserWindowSerializable<T>]`.
   *
   * This is a structural walk rather than a plain union because TypeScript
   * never gives an `interface` an implicit index signature: a union arm of
   * `{ [key: string]: unknown }` would reject every user-declared interface,
   * including `Ende.FileInfo`. Recursing through properties instead accepts
   * interfaces, and rejects the values that silently serialize to `{}` —
   * `Date`, `Map`, `Set`, class instances with methods, and functions.
   *
   * `unknown extends T` holds only for `unknown` and `any`. Both are let
   * through: nothing can be proven about them, and rejecting them would
   * break `Record<string, unknown>` payloads.
   *
   * `undefined` (and optional) properties are dropped during serialization,
   * and a handler that returns nothing resolves as `null` in the webview.
   *
   * @category Desktop */
  export type BrowserWindowSerializable<T> = unknown extends T ? T
    : T extends BrowserWindowLeaf ? T
    : T extends (...args: any[]) => any ? never
    : T extends readonly (infer U)[] ? readonly BrowserWindowSerializable<U>[]
    : T extends object ? { [K in keyof T]: BrowserWindowSerializable<T[K]> }
    : never;

  /** The default bindings type: any set of async handlers.
   *
   * Handler parameters are `any[]` because the webview may call a binding
   * with arbitrary arguments — nothing checks them at runtime. Supply an
   * explicit type argument to {@linkcode BrowserWindow} to have the
   * arguments of {@linkcode BrowserWindow.bind} handlers checked and
   * inferred. Handler return values are checked either way.
   *
   * @category Desktop */
  export type WindowBindings = Record<
    string,
    (this: BrowserWindow, ...args: any[]) => Promise<unknown>
  >;

  /** Intersected with a handler's own type to reject non-serializable return
   * values at the call site of {@linkcode BrowserWindow.bind}.
   *
   * The check lives here, in parameter position, rather than as an
   * `R extends BrowserWindowSerializable<R>` type-parameter constraint,
   * because a type parameter constrained by a conditional type over itself
   * is circular (TS2313). Intersecting the string makes the mismatch print
   * the reason.
   *
   * @category Desktop */
  export type BrowserWindowSerializableCheck<F> = F extends
    (...args: any[]) => Promise<infer P>
    ? [P] extends [BrowserWindowSerializable<P>] ? unknown
    : "binding handler must resolve with a serializable value"
    : unknown;

  /** Constrains T to a record of async binding functions taking and
   * resolving with serializable values.
   *
   * Each handler is validated and then passed through unchanged, so that
   * {@linkcode BrowserWindow.bind} keeps the caller's own parameter types.
   * Replacing `T[K]` with a common supertype here would instead force every
   * handler's parameters to be checked contravariantly against that
   * supertype, rejecting any handler that narrows them.
   *
   * @category Desktop */
  export type ValidBindings<T> = {
    [K in keyof T]: T[K] extends (...args: infer A) => Promise<infer P>
      ? [A, P] extends
        [BrowserWindowSerializable<A>, BrowserWindowSerializable<P>] ? T[K]
      : never
      : never;
  };

  /** An entry in an application, context, dock or tray menu: a clickable item,
   * a submenu, a separator, or an item with a platform-defined `role`.
   *
   * @category Desktop */
  export type MenuItem =
    | {
      item: {
        label: string;
        id?: string;
        accelerator?: string;
        enabled: boolean;
        /** Show a checkmark next to the item. Supported on all
         * platforms. Defaults to `false`. */
        checked?: boolean;
        /** PNG-encoded image bytes shown next to the label, like
         * {@linkcode Tray.setIcon}. Supported on macOS and Windows;
         * ignored on Linux. On macOS a monochrome black+alpha PNG is
         * rendered as a template image, tinting to white when the item
         * is highlighted. */
        icon?: Uint8Array;
        /** Tooltip shown when hovering over the item. macOS only. */
        tooltip?: string;
      };
    }
    | {
      submenu: {
        label: string;
        items: MenuItem[];
      };
    }
    | "separator"
    | {
      role: {
        role: string;
      };
    };

  /** The `detail` of a {@linkcode BrowserWindow} `resize` event: the window's
   * new size.
   *
   * @category Desktop */
  export interface BrowserWindowResizeDetail {
    width: number;
    height: number;
  }

  /** The `detail` of a {@linkcode BrowserWindow} `move` event: the window's new
   * position.
   *
   * @category Desktop */
  export interface BrowserWindowMoveDetail {
    x: number;
    y: number;
  }

  /** The `detail` of a `menuclick` or `contextmenuclick` event: the `id` of the
   * clicked {@linkcode MenuItem}.
   *
   * @category Desktop */
  export interface MenuClickDetail {
    id: string;
  }

  /** Events a {@linkcode BrowserWindow} fires, by type.
   *
   * @category Desktop */
  export interface BrowserWindowEventMap {
    keydown: KeyboardEvent;
    keyup: KeyboardEvent;
    mousedown: MouseEvent;
    mouseup: MouseEvent;
    click: MouseEvent;
    dblclick: MouseEvent;
    mousemove: MouseEvent;
    mouseenter: MouseEvent;
    mouseleave: MouseEvent;
    wheel: WheelEvent;
    focus: FocusEvent;
    blur: FocusEvent;

    // non-standard events
    resize: CustomEvent<BrowserWindowResizeDetail>;
    move: CustomEvent<BrowserWindowMoveDetail>;
    /** Fires after a navigation finishes loading. */
    load: Event;
    /** Fires when the user asks to close the window: its close button,
     * Cmd+W, Alt+F4 or the window manager's close action. The event is
     * cancelable. Call `preventDefault()` to keep the window open, for example
     * to ask about unsaved changes, and call {@linkcode BrowserWindow.close}
     * later to close it. Without a listener, or if no listener calls
     * `preventDefault()`, the window closes.
     *
     * Listeners must run within about 5 seconds of the request, or the window
     * closes anyway, so a busy or hung JS thread can't leave a window the user
     * can't close. Time spent in `alert()`, `confirm()` and `prompt()` doesn't
     * count. A late event is no longer cancelable. Once a listener has called
     * `preventDefault()`, the window stays open for as long as it needs, for
     * example while the page asks the user with `executeJs`.
     *
     * Not fired by {@linkcode BrowserWindow.close}, or when the app quits. */
    close: Event;
    menuclick: CustomEvent<MenuClickDetail>;
    contextmenuclick: CustomEvent<MenuClickDetail>;
  }

  /** The `on<event>` handler properties of a {@linkcode BrowserWindow}, one for
   * each event in {@linkcode BrowserWindowEventMap}.
   *
   * @category Desktop */
  export type BrowserWindowEventHandlers = {
    [K in keyof BrowserWindowEventMap as `on${K}`]:
      | ((this: BrowserWindow, ev: BrowserWindowEventMap[K]) => any)
      | null;
  };

  /** Adds the {@linkcode BrowserWindowEventHandlers} properties to
   * {@linkcode BrowserWindow}.
   *
   * @category Desktop */
  export interface BrowserWindow<T extends ValidBindings<T> = WindowBindings>
    extends BrowserWindowEventHandlers {}

  /** A native app window. It shows a web page, except with the `raw` backend,
   * which draws to a WebGPU surface instead (see
   * {@linkcode BrowserWindow.getNativeWindow}). Only available in apps compiled
   * with `ende desktop`.
   *
   * @category Desktop */
  export class BrowserWindow<
    T extends ValidBindings<T> = WindowBindings,
  > extends EventTarget {
    /** Create a window.
     *
     * The first `BrowserWindow` an app creates takes over the app's initial
     * window, which is created at startup from `desktop.initialWindow` in
     * `ende.json` and is already loading the app's page. Its creation-time
     * options (`frameless`, `noActivate`, `transparentTitlebar` and
     * `transparent`) can't change, so set them in `desktop.initialWindow`.
     * `width` and `height` resize it, and `visible: false` hides it. With
     * `desktop.initialWindow.showOnFirstLoad` set to `false`, it stays hidden
     * until {@linkcode BrowserWindow.show} is called. */
    constructor(options?: BrowserWindowOptions);

    readonly windowId: number;

    /** Expose `fn` to the webview under `name`.
     *
     * The resolved value must be serializable; see
     * {@linkcode BrowserWindowSerializable}. This is checked even when `T` is
     * left to its default, so returning e.g. a `Date` is a type error rather
     * than an empty object at runtime. */
    bind<N extends keyof T, F extends T[N]>(
      name: N,
      fn: F & BrowserWindowSerializableCheck<F>,
    ): void;
    unbind<N extends keyof T>(name: N): void;
    /** @throws {BrowserWindowValue} */
    executeJs(script: string): Promise<BrowserWindowValue>;

    /** Render the window's current page to a PDF and resolve with its bytes.
     * With {@linkcode PrintToPdfOptions.path}, the bytes are also written to
     * that file before the promise resolves.
     *
     * Works on hidden windows too (see {@linkcode BrowserWindowOptions.visible}),
     * so an app can make PDFs without showing a window.
     *
     * ```ts
     * const win = new Ende.BrowserWindow({ visible: false });
     * win.addEventListener("load", async () => {
     *   const pdf = await win.printToPdf({ path: "report.pdf" });
     *   console.log(`wrote ${pdf.length} bytes`);
     * }, { once: true });
     * ```
     *
     * Rejects with {@linkcode Ende.errors.NotCapable} if writing `path` isn't
     * permitted, {@linkcode Ende.errors.NotSupported} on the `raw` backend,
     * which has no web page, and {@linkcode Ende.errors.BadResource} if the
     * window is closed.
     *
     * @tags allow-write */
    printToPdf(options?: PrintToPdfOptions): Promise<Uint8Array>;

    setTitle(title: string): void;

    getSize(): [number, number];
    setSize(width: number, height: number): void;

    getPosition(): [number, number];
    setPosition(x: number, y: number): void;

    isResizable(): boolean;
    setResizable(resizable: boolean): void;

    isAlwaysOnTop(): boolean;
    setAlwaysOnTop(alwaysOnTop: boolean): void;

    /** Get the window's overall opacity, a uniform factor in the range `0`–`1`
     * where `1` is fully opaque. */
    getOpacity(): number;
    /** Set the window's overall opacity, a uniform factor in the range `0`–`1`
     * where `1` is fully opaque (the default) and `0` is fully transparent.
     * Fades the entire window — web content and native chrome alike — like CSS
     * `opacity`. Out-of-range values are clamped. No-op on backends without
     * opacity support. */
    setOpacity(opacity: number): void;

    isClosed(): boolean;
    /** Close the window. It closes right away and doesn't fire a `close`
     * event, so it's safe to call from a `close` listener.
     *
     * A window whose WebGPU surface was taken with
     * {@linkcode BrowserWindow.getNativeWindow} is hidden instead, because
     * destroying it would leave the surface's native handles dangling. */
    close(): void;

    isVisible(): boolean;
    show(): void;
    hide(): void;
    focus(): void;
    /** Load `url`, an absolute URL, in the window.
     *
     * To show one of the app's own pages, use the app's origin. With the
     * `webview` backend on macOS and Windows that is `app://<host>`, where
     * `<host>` is the app identifier, lowercased: the name in
     * `ENDE_SERVE_ADDRESS` (`memory:<host>`). A page can use
     * `location.origin`. Elsewhere the app is at `http://127.0.0.1:<port>`
     * (`ENDE_SERVE_ADDRESS` is `tcp:127.0.0.1:<port>`). */
    navigate(url: string): void;
    /** Open a DevTools window.
     *
     * By default both targets are shown. Pass an options object to
     * select which targets to inspect. At least one must be `true`.
     */
    openDevtools(options?: OpenDevtoolsOptions): void;
    reload(): void;

    setApplicationMenu(menu: MenuItem[]): void;
    /** Pop up a context menu inside this window.
     *
     * `x` and `y` are window-relative CSS pixels with a top-left origin — the
     * same space as a DOM mouse event's `clientX` / `clientY`, so those can be
     * forwarded unchanged:
     *
     * ```ts
     * win.addEventListener("mousedown", (e) => {
     *   if (e.button === 2) win.showContextMenu(e.clientX, e.clientY, menu);
     * });
     * ```
     *
     * The platform may shift the menu to keep it on screen when it does not
     * fit below or to the right of that point.
     */
    showContextMenu(x: number, y: number, menu: MenuItem[]): void;

    /** The window's WebGPU surface. Only windows of the `raw` backend have
     * one (`"desktop": { "backend": "raw" }` in ende.json); elsewhere this
     * throws. */
    getNativeWindow(): Ende.UnsafeWindowSurface;

    addEventListener<K extends keyof BrowserWindowEventMap>(
      type: K,
      listener: (this: BrowserWindow, ev: BrowserWindowEventMap[K]) => any,
      options?: boolean | AddEventListenerOptions,
    ): void;
    addEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | AddEventListenerOptions,
    ): void;
    removeEventListener<K extends keyof BrowserWindowEventMap>(
      type: K,
      listener: (this: BrowserWindow, ev: BrowserWindowEventMap[K]) => any,
      options?: boolean | EventListenerOptions,
    ): void;
    removeEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | EventListenerOptions,
    ): void;
  }

  /** The `detail` of a {@linkcode Dock} `reopen` event.
   *
   * @category Desktop */
  export interface DockReopenDetail {
    hasVisibleWindows: boolean;
  }

  /** Events a {@linkcode Dock} fires, by type.
   *
   * @category Desktop */
  export interface DockEventMap {
    menuclick: CustomEvent<MenuClickDetail>;
    reopen: CustomEvent<DockReopenDetail>;
  }

  /** The `on<event>` handler properties of a {@linkcode Dock}, one for each
   * event in {@linkcode DockEventMap}.
   *
   * @category Desktop */
  export type DockEventHandlers = {
    [K in keyof DockEventMap as `on${K}`]:
      | ((this: Dock, ev: DockEventMap[K]) => any)
      | null;
  };

  /** Adds the {@linkcode DockEventHandlers} properties to {@linkcode Dock}.
   *
   * @category Desktop */
  export interface Dock extends DockEventHandlers {}

  /** App-level dock / taskbar handle.
   *
   * A `"reopen"` event fires on macOS when the user clicks the dock icon;
   * the default behavior of showing the last hidden window is swallowed,
   * so listeners decide what (if anything) to do.
   *
   * @category Desktop
   */
  export class Dock extends EventTarget {
    constructor();

    /** Set a short text badge on the app's dock icon (macOS) or taskbar
     * icon (Windows), or prefix the focused window's title on Linux.
     * Pass `null` or an empty string to clear the badge. */
    setBadge(text: string | null): void;

    /** Bounce the dock icon (macOS), flash the focused window's taskbar
     * button (Windows), or set the urgency hint on the focused window
     * (Linux).
     *
     * When `critical` is `false` (the default) this triggers a single
     * bounce; when `true` it bounces continuously until the app is
     * focused. */
    bounce(critical?: boolean): void;

    /** Set a custom right-click menu on the app's dock icon. Pass
     * `null` to remove any menu previously set.
     *
     * macOS only. Click events are delivered as `"menuclick"` events on
     * {@linkcode Ende.dock}. No-op on Windows and Linux. */
    setMenu(menu: MenuItem[] | null): void;

    /** Show or hide the app's dock icon.
     *
     * macOS only — controls the app's activation policy. No-op on
     * Windows and Linux. */
    setVisible(visible: boolean): void;

    addEventListener<K extends keyof DockEventMap>(
      type: K,
      listener: (this: Dock, ev: DockEventMap[K]) => any,
      options?: boolean | AddEventListenerOptions,
    ): void;
    addEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | AddEventListenerOptions,
    ): void;
    removeEventListener<K extends keyof DockEventMap>(
      type: K,
      listener: (this: Dock, ev: DockEventMap[K]) => any,
      options?: boolean | EventListenerOptions,
    ): void;
    removeEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | EventListenerOptions,
    ): void;
  }

  /** App-level dock / taskbar singleton.
   *
   * @category Desktop */
  export const dock: Dock;

  /** The tray icon's bounding rectangle in screen coordinates, in the same
   * top-left-origin space as {@linkcode BrowserWindow.setPosition}. Use it to
   * anchor a popover window under the icon.
   *
   * @category Desktop */
  export interface TrayBounds {
    x: number;
    y: number;
    width: number;
    height: number;
  }

  /** Options for {@linkcode Tray.attachPanel}.
   *
   * @category Desktop */
  export interface TrayPanelOptions {
    /** URL to load in the panel window. */
    url?: string;
    /** Panel width in pixels. @default {360} */
    width?: number;
    /** Panel height in pixels. @default {480} */
    height?: number;
    /** Hide the panel when it loses focus (click-outside to dismiss).
     * @default {true} */
    hideOnBlur?: boolean;
    /** Override where the panel is placed. Receives the tray icon's bounds
     * and the panel size, and returns the top-left screen position. The
     * default centers the panel horizontally under the icon — correct for a
     * top menu bar; provide this to place it elsewhere (e.g. above a
     * bottom-edge taskbar). */
    position?: (
      trayBounds: TrayBounds,
      panelSize: { width: number; height: number },
    ) => { x: number; y: number };
  }

  /** Handle to a tray-attached popover window created by
   * {@linkcode Tray.attachPanel}.
   *
   * @category Desktop */
  export interface TrayPanel {
    /** The underlying panel window — use it to `bind()`, `executeJs()`,
     * open devtools, etc. */
    readonly window: BrowserWindow;
    /** Whether the panel is currently shown. */
    readonly visible: boolean;
    /** Show the panel, positioned under the tray icon. */
    show(): void;
    /** Hide the panel. */
    hide(): void;
    /** Toggle the panel's visibility. */
    toggle(): void;
    /** Detach the panel: remove the tray/blur listeners and close the
     * window. */
    destroy(): void;
  }

  /** Events a {@linkcode Tray} fires, by type.
   *
   * @category Desktop */
  export interface TrayEventMap {
    click: MouseEvent;
    dblclick: MouseEvent;
    menuclick: CustomEvent<MenuClickDetail>;
  }

  /** The `on<event>` handler properties of a {@linkcode Tray}, one for each
   * event in {@linkcode TrayEventMap}.
   *
   * @category Desktop */
  export type TrayEventHandlers = {
    [K in keyof TrayEventMap as `on${K}`]:
      | ((this: Tray, ev: TrayEventMap[K]) => any)
      | null;
  };

  /** Adds the {@linkcode TrayEventHandlers} properties to {@linkcode Tray}.
   *
   * @category Desktop */
  export interface Tray extends TrayEventHandlers {}

  /** A persistent icon in the OS status area (macOS menu bar extras,
   * Windows system tray, Linux AppIndicator).
   *
   * The icon is removed from the OS when {@linkcode Tray.destroy} is
   * called. Multiple trays may be created.
   *
   * @category Desktop
   */
  export class Tray extends EventTarget implements Disposable {
    constructor();

    readonly trayId: number;

    /** Set the tray icon image from PNG-encoded bytes. */
    setIcon(pngBytes: Uint8Array): void;

    /** Set the tray icon used in OS dark mode. Pass `null` to clear
     * it. */
    setIconDark(pngBytes: Uint8Array | null): void;

    /** Set the tooltip shown on hover. Pass `null` or an empty string
     * to clear the tooltip. */
    setTooltip(text: string | null): void;

    /** Set the right-click context menu. Click events are delivered as
     * `"menuclick"` events on the tray. Pass `null` to remove any
     * menu previously set. */
    setMenu(menu: MenuItem[] | null): void;

    /** The tray icon's bounding rectangle in screen coordinates, or `null`
     * if the icon has no on-screen position yet or the platform can't report
     * it. Typically called from a `"click"` handler to position a popover
     * {@linkcode BrowserWindow} (created with `frameless` + `noActivate`)
     * under the icon. */
    getBounds(): TrayBounds | null;

    /** Attach a frameless, non-activating popover window to this tray icon
     * (the classic menu-bar-app pattern). The returned panel toggles on tray
     * click, is positioned under the icon via {@linkcode Tray.getBounds}, and
     * hides when it loses focus.
     *
     * Convenience built on the primitives; for full control create a
     * `frameless` + `noActivate` {@linkcode BrowserWindow} yourself.
     *
     * ```ts
     * const tray = new Ende.Tray();
     * tray.setIcon(iconBytes);
     * const panel = tray.attachPanel({ url: "https://localhost:8000/panel" });
     * panel.window.bind("doThing", async () => { ... });
     * ```
     *
     * Pass a string as shorthand for `{ url }`. On Linux the icon position
     * can't be queried, so the panel shows at its last position rather than
     * anchored to the icon. */
    attachPanel(options: TrayPanelOptions | string): TrayPanel;

    /** Remove the tray icon from the OS status area. The instance must
     * not be used after this call. */
    destroy(): void;

    [Symbol.dispose](): void;

    addEventListener<K extends keyof TrayEventMap>(
      type: K,
      listener: (this: Tray, ev: TrayEventMap[K]) => any,
      options?: boolean | AddEventListenerOptions,
    ): void;
    addEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | AddEventListenerOptions,
    ): void;
    removeEventListener<K extends keyof TrayEventMap>(
      type: K,
      listener: (this: Tray, ev: TrayEventMap[K]) => any,
      options?: boolean | EventListenerOptions,
    ): void;
    removeEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | EventListenerOptions,
    ): void;
  }
}
