// Copyright 2018-2026 the Deno authors. MIT license.

import { core, primordials } from "ext:core/mod.js";
const {
  ObjectDefineProperty,
  ObjectGetOwnPropertyDescriptor,
  PromiseReject,
  queueMicrotask,
  ReflectApply,
  TypeError,
} = primordials;

const event = core.loadExtScript("ext:ende_web/02_event.js");
const loadBase64 = () => core.loadExtScript("ext:ende_web/05_base64.js");
const loadEncoding = () =>
  core.loadExtScript("ext:ende_web/08_text_encoding.js");
// console is installed eagerly (its impl is a thin cppgc port) so the global
// stays a writable, identity-stable instance: `wrapConsole` (--inspect) patches
// the same object the program sees, and the serve-worker path in 99_main.js can
// reassign `console` to add a per-worker log prefix.
const console = core.loadExtScript("ext:ende_web/01_console.js");
const worker = core.loadExtScript("ext:runtime/11_workers.js");
const performance = core.loadExtScript("ext:ende_web/15_performance.js");
// crypto is installed eagerly: the impl is a thin cppgc port, so eager eval is
// cheap. `crypto.crypto` itself is a getter that mints the cppgc Crypto
// instance lazily (see the `crypto` attribute below).
const crypto = core.loadExtScript("ext:ende_crypto/00_crypto.js");
const url = core.loadExtScript("ext:ende_web/00_url.js");
const location = core.loadExtScript("ext:ende_web/12_location.js");
const loadUrlPattern = () =>
  core.loadExtScript("ext:ende_web/01_urlpattern.js");
const loadHeaders = () => core.loadExtScript("ext:ende_fetch/20_headers.js");
// 06_streams.js is the 208 KB web-streams polyfill. Defer until a global
// stream class (ReadableStream/WritableStream/TransformStream/etc.) is
// accessed.
let _streamsMod;
const lazyStreams = () =>
  _streamsMod ??
    (_streamsMod = core.loadExtScript("ext:ende_web/06_streams.js"));
// caches/CacheStorage/Cache transitively pulls 06_streams via 22_body.
let _cacheMod;
const lazyCache = () =>
  _cacheMod ??
    (_cacheMod = core.loadExtScript("ext:ende_cache/01_cache.js"));
// CompressionStream/DecompressionStream pull TransformStream from 06_streams.
let _compressionMod;
const lazyCompression = () =>
  _compressionMod ??
    (_compressionMod = core.loadExtScript("ext:ende_web/14_compression.js"));
// Request/Response/fetch/EventSource each chain through 22_body -> 06_streams.
let _requestMod;
const lazyRequest = () =>
  _requestMod ??
    (_requestMod = core.loadExtScript("ext:ende_fetch/23_request.js"));
let _responseMod;
const lazyResponse = () =>
  _responseMod ??
    (_responseMod = core.loadExtScript("ext:ende_fetch/23_response.js"));
let _fetchMod;
const lazyFetch = () =>
  _fetchMod ?? (_fetchMod = core.loadExtScript("ext:ende_fetch/26_fetch.js"));
let _eventSourceMod;
const lazyEventSource = () =>
  _eventSourceMod ??
    (_eventSourceMod = core.loadExtScript("ext:ende_fetch/27_eventsource.js"));
const loadFileReader = () =>
  core.loadExtScript("ext:ende_web/10_filereader.js");
const loadBroadcastChannel = () =>
  core.loadExtScript("ext:ende_web/01_broadcast_channel.js");
const file = core.loadExtScript("ext:ende_web/09_file.js");
const loadFormData = () => core.loadExtScript("ext:ende_fetch/21_formdata.js");
const messagePort = core.loadExtScript("ext:ende_web/13_message_port.js");
const webidl = core.loadExtScript("ext:ende_webidl/00_webidl.js");
const {
  DOMException,
  QuotaExceededError,
} = core.loadExtScript("ext:ende_web/01_dom_exception.js");
const abortSignal = core.loadExtScript("ext:ende_web/03_abort_signal.js");
const loadLocks = core.createLazyLoader("ext:ende_web/locks.js");
const timers = core.loadExtScript("ext:ende_web/02_timers.js");
const { loadWebGPU } = core.loadExtScript("ext:ende_webgpu/00_init.js");
import { unstableIds } from "ext:runtime/90_ende_ns.js";

const loadImage = core.createLazyLoader("ext:ende_image/01_image.js");
const loadCanvas = core.createLazyLoader("ext:ende_canvas/01_canvas.js");
let _imageDataMod;
const loadImageData = () =>
  _imageDataMod ??
    (_imageDataMod = core.loadExtScript("ext:ende_web/16_image_data.js"));
let _geometryMod;
const loadGeometry = () =>
  _geometryMod ??
    (_geometryMod = core.loadExtScript("ext:ende_web/17_geometry.js"));
const loadWebSocket = core.createLazyLoader(
  "ext:ende_websocket/01_websocket.js",
);
const loadWebSocketStream = core.createLazyLoader(
  "ext:ende_websocket/02_websocketstream.js",
);
const loadWebTransport = core.createLazyLoader(
  "ext:ende_web/webtransport.js",
);

// Like any Web IDL attribute getter, a getter of the global object uses the
// global object for a nullish receiver and rejects a receiver that isn't the
// global object.
function assertGlobalReceiver(receiver) {
  if (receiver !== undefined && receiver !== null && receiver !== globalThis) {
    throw new TypeError("Illegal invocation");
  }
}

// (Ende only.) A Web IDL operation of an interface the global object
// implements, named `name`, with the given `length`. Like such an operation
// does, it uses the global object for a nullish receiver and rejects any
// other, throwing a TypeError, or returning a promise rejected with one if
// `returnsPromise`. It calls the function `getImplementation` returns, so
// that function can load lazily on the first call.
function globalOperation(name, length, returnsPromise, getImplementation) {
  const operation = {
    [name](...args) {
      if (this !== undefined && this !== null && this !== globalThis) {
        const error = new TypeError("Illegal invocation");
        if (returnsPromise) return PromiseReject(error);
        throw error;
      }
      return ReflectApply(getImplementation(), globalThis, args);
    },
  }[name];
  ObjectDefineProperty(operation, "length", {
    __proto__: null,
    value: length,
    configurable: true,
  });
  return operation;
}

// (Ende only.) The descriptor of a Web IDL readonly attribute of the global
// object: a getter named "get <name>" and no setter, so assigning to it
// throws in strict mode.
function readonlyGlobalAttribute(name, getValue) {
  return {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get [name]() {
        assertGlobalReceiver(this);
        return getValue();
      },
    }, name),
  };
}

// (Ende only.) The descriptor of a Web IDL [Replaceable] readonly attribute of
// the global object: its setter, named "set <name>", replaces the attribute
// with an own data property holding the assigned value.
function replaceableGlobalAttribute(name, getValue) {
  return {
    __proto__: null,
    ...ObjectGetOwnPropertyDescriptor({
      get [name]() {
        assertGlobalReceiver(this);
        return getValue();
      },
      set [name](value) {
        assertGlobalReceiver(this);
        ObjectDefineProperty(globalThis, name, {
          __proto__: null,
          value,
          writable: true,
          enumerable: true,
          configurable: true,
        });
      },
    }, name),
  };
}

// `self` of Window, which is [Replaceable], and of WorkerGlobalScope, which
// isn't.
const windowSelfDescriptor = replaceableGlobalAttribute(
  "self",
  () => globalThis,
);
const workerSelfDescriptor = readonlyGlobalAttribute("self", () => globalThis);

// (Ende only.) The origin of the program or worker is that of its `location`:
// "null" without one, or when it is opaque, as for a file: or data: URL.
function locationOrigin() {
  const href = location.getLocationHref();
  return href === undefined ? "null" : new url.URL(href).origin;
}

// https://developer.mozilla.org/en-US/docs/Web/API/WindowOrWorkerGlobalScope
const windowOrWorkerGlobalScope = {
  AbortController: core.propNonEnumerable(abortSignal.AbortController),
  AbortSignal: core.propNonEnumerable(abortSignal.AbortSignal),
  Blob: core.propNonEnumerable(file.Blob),
  BroadcastChannel: core.propNonEnumerableLazyLoaded(
    (m) => m.BroadcastChannel,
    loadBroadcastChannel,
  ),
  ByteLengthQueuingStrategy: core.propNonEnumerableLazyLoaded(
    (s) => s.ByteLengthQueuingStrategy,
    lazyStreams,
  ),
  CloseEvent: core.propNonEnumerable(event.CloseEvent),
  CompressionStream: core.propNonEnumerableLazyLoaded(
    (c) => c.CompressionStream,
    lazyCompression,
  ),
  CountQueuingStrategy: core.propNonEnumerableLazyLoaded(
    (s) => s.CountQueuingStrategy,
    lazyStreams,
  ),
  CryptoKey: core.propNonEnumerable(crypto.CryptoKey),
  CustomEvent: core.propNonEnumerable(event.CustomEvent),
  DecompressionStream: core.propNonEnumerableLazyLoaded(
    (c) => c.DecompressionStream,
    lazyCompression,
  ),
  DOMException: core.propNonEnumerable(DOMException),
  QuotaExceededError: core.propNonEnumerable(QuotaExceededError),
  DOMMatrix: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMMatrix,
    loadGeometry,
  ),
  DOMMatrixReadOnly: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMMatrixReadOnly,
    loadGeometry,
  ),
  DOMPoint: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMPoint,
    loadGeometry,
  ),
  DOMPointReadOnly: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMPointReadOnly,
    loadGeometry,
  ),
  DOMQuad: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMQuad,
    loadGeometry,
  ),
  DOMRect: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMRect,
    loadGeometry,
  ),
  DOMRectReadOnly: core.propNonEnumerableLazyLoaded(
    (geometry) => geometry.DOMRectReadOnly,
    loadGeometry,
  ),
  ErrorEvent: core.propNonEnumerable(event.ErrorEvent),
  Event: core.propNonEnumerable(event.Event),
  EventTarget: core.propNonEnumerable(event.EventTarget),
  File: core.propNonEnumerable(file.File),
  FileReader: core.propNonEnumerableLazyLoaded(
    (m) => m.FileReader,
    loadFileReader,
  ),
  FormData: core.propNonEnumerableLazyLoaded((m) => m.FormData, loadFormData),
  Headers: core.propNonEnumerableLazyLoaded((m) => m.Headers, loadHeaders),
  ImageData: core.propNonEnumerableLazyLoaded(
    (m) => m.ImageData,
    loadImageData,
  ),
  ImageBitmap: core.propNonEnumerableLazyLoaded(
    (image) => image.ImageBitmap,
    loadImage,
  ),
  MessageEvent: core.propNonEnumerable(event.MessageEvent),
  Performance: core.propNonEnumerable(performance.Performance),
  PerformanceEntry: core.propNonEnumerable(performance.PerformanceEntry),
  PerformanceMark: core.propNonEnumerable(performance.PerformanceMark),
  PerformanceMeasure: core.propNonEnumerable(performance.PerformanceMeasure),
  PerformanceObserver: core.propNonEnumerable(performance.PerformanceObserver),
  PerformanceObserverEntryList: core.propNonEnumerable(
    performance.PerformanceObserverEntryList,
  ),
  PromiseRejectionEvent: core.propNonEnumerable(event.PromiseRejectionEvent),
  ProgressEvent: core.propNonEnumerable(event.ProgressEvent),
  ReadableStream: core.propNonEnumerableLazyLoaded(
    (s) => s.ReadableStream,
    lazyStreams,
  ),
  ReadableStreamDefaultReader: core.propNonEnumerableLazyLoaded(
    (s) => s.ReadableStreamDefaultReader,
    lazyStreams,
  ),
  Request: core.propNonEnumerableLazyLoaded(
    (r) => r.Request,
    lazyRequest,
  ),
  Response: core.propNonEnumerableLazyLoaded(
    (r) => r.Response,
    lazyResponse,
  ),
  TextDecoder: core.propNonEnumerableLazyLoaded(
    (m) => m.TextDecoder,
    loadEncoding,
  ),
  TextEncoder: core.propNonEnumerableLazyLoaded(
    (m) => m.TextEncoder,
    loadEncoding,
  ),
  TextDecoderStream: core.propNonEnumerableLazyLoaded(
    (m) => m.TextDecoderStream,
    loadEncoding,
  ),
  TextEncoderStream: core.propNonEnumerableLazyLoaded(
    (m) => m.TextEncoderStream,
    loadEncoding,
  ),
  TransformStream: core.propNonEnumerableLazyLoaded(
    (s) => s.TransformStream,
    lazyStreams,
  ),
  URL: core.propNonEnumerable(url.URL),
  URLPattern: core.propNonEnumerableLazyLoaded(
    (m) => m.URLPattern,
    loadUrlPattern,
  ),
  URLSearchParams: core.propNonEnumerable(url.URLSearchParams),
  WebSocket: core.propNonEnumerableLazyLoaded(
    (ws) => ws.WebSocket,
    loadWebSocket,
  ),
  MessageChannel: core.propNonEnumerable(messagePort.MessageChannel),
  MessagePort: core.propNonEnumerable(messagePort.MessagePort),
  Worker: core.propNonEnumerable(worker.Worker),
  WritableStream: core.propNonEnumerableLazyLoaded(
    (s) => s.WritableStream,
    lazyStreams,
  ),
  WritableStreamDefaultWriter: core.propNonEnumerableLazyLoaded(
    (s) => s.WritableStreamDefaultWriter,
    lazyStreams,
  ),
  WritableStreamDefaultController: core.propNonEnumerableLazyLoaded(
    (s) => s.WritableStreamDefaultController,
    lazyStreams,
  ),
  ReadableByteStreamController: core.propNonEnumerableLazyLoaded(
    (s) => s.ReadableByteStreamController,
    lazyStreams,
  ),
  ReadableStreamBYOBReader: core.propNonEnumerableLazyLoaded(
    (s) => s.ReadableStreamBYOBReader,
    lazyStreams,
  ),
  ReadableStreamBYOBRequest: core.propNonEnumerableLazyLoaded(
    (s) => s.ReadableStreamBYOBRequest,
    lazyStreams,
  ),
  ReadableStreamDefaultController: core.propNonEnumerableLazyLoaded(
    (s) => s.ReadableStreamDefaultController,
    lazyStreams,
  ),
  TransformStreamDefaultController: core.propNonEnumerableLazyLoaded(
    (s) => s.TransformStreamDefaultController,
    lazyStreams,
  ),
  // (Ende only.) Operations are data properties holding methods, which aren't
  // constructors, also when they load lazily (see globalOperation).
  atob: core.propWritable(
    globalOperation("atob", 1, false, () => loadBase64().atob),
  ),
  btoa: core.propWritable(
    globalOperation("btoa", 1, false, () => loadBase64().btoa),
  ),
  // (Ende only.) Ende has no insecure contexts, and every program can share
  // memory with its workers and read precise times, as only a cross-origin
  // isolated page can.
  crossOriginIsolated: readonlyGlobalAttribute(
    "crossOriginIsolated",
    () => true,
  ),
  createImageBitmap: core.propWritable(
    globalOperation(
      "createImageBitmap",
      1,
      true,
      () => loadImage().createImageBitmap,
    ),
  ),
  clearInterval: core.propWritable(
    globalOperation("clearInterval", 0, false, () => timers.clearInterval),
  ),
  clearTimeout: core.propWritable(
    globalOperation("clearTimeout", 0, false, () => timers.clearTimeout),
  ),
  caches: readonlyGlobalAttribute("caches", () => lazyCache().cacheStorage()),
  CacheStorage: core.propNonEnumerableLazyLoaded(
    (c) => c.CacheStorage,
    lazyCache,
  ),
  Cache: core.propNonEnumerableLazyLoaded(
    (c) => c.Cache,
    lazyCache,
  ),
  console: core.propNonEnumerable(
    new console.Console((msg, level) => core.print(msg, level > 1)),
  ),
  crypto: readonlyGlobalAttribute("crypto", () => crypto.crypto),
  Crypto: core.propNonEnumerable(crypto.Crypto),
  SubtleCrypto: core.propNonEnumerable(crypto.SubtleCrypto),
  // `fetch` is installed as a plain data descriptor whose value is a lazy
  // wrapper function (not an accessor descriptor). node:test's `mock.method`
  // reads `descriptor.value` and rejects accessor descriptors as
  // non-mockable. The wrapper forwards to the real implementation, lazily
  // loading 26_fetch on first call.
  fetch: core.propWritable(
    globalOperation("fetch", 1, true, () => lazyFetch().fetch),
  ),
  EventSource: core.propWritableLazyLoaded(
    (e) => e.EventSource,
    lazyEventSource,
  ),
  isSecureContext: readonlyGlobalAttribute("isSecureContext", () => true),
  origin: replaceableGlobalAttribute("origin", locationOrigin),
  // (Ende only.) A [Replaceable] attribute, not a data property.
  performance: replaceableGlobalAttribute(
    "performance",
    () => performance.performance,
  ),
  reportError: core.propWritable(
    globalOperation("reportError", 1, false, () => event.reportError),
  ),
  setInterval: core.propWritable(
    globalOperation("setInterval", 1, false, () => timers.setInterval),
  ),
  setTimeout: core.propWritable(
    globalOperation("setTimeout", 1, false, () => timers.setTimeout),
  ),
  structuredClone: core.propWritable(
    globalOperation(
      "structuredClone",
      1,
      false,
      () => messagePort.structuredClone,
    ),
  ),
  // Replaces the one libs/core/01_core.js puts on the global object.
  queueMicrotask: core.propWritable(
    globalOperation("queueMicrotask", 1, false, () => queueMicrotask),
  ),
  // Branding as a WebIDL object
  [webidl.brand]: core.propNonEnumerable(webidl.brand),

  OffscreenCanvas: core.propNonEnumerableLazyLoaded(
    (canvas) => canvas.OffscreenCanvas,
    loadCanvas,
  ),
  ImageBitmapRenderingContext: core.propNonEnumerableLazyLoaded(
    (canvas) => canvas.ImageBitmapRenderingContext,
    loadCanvas,
  ),
  GPU: core.propNonEnumerableLazyLoaded((webgpu) => webgpu.GPU, loadWebGPU),
  GPUAdapter: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUAdapter,
    loadWebGPU,
  ),
  GPUAdapterInfo: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUAdapterInfo,
    loadWebGPU,
  ),
  GPUBuffer: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUBuffer,
    loadWebGPU,
  ),
  GPUBufferUsage: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUBufferUsage,
    loadWebGPU,
  ),
  GPUCanvasContext: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUCanvasContext,
    loadWebGPU,
  ),
  GPUColorWrite: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUColorWrite,
    loadWebGPU,
  ),
  GPUCommandBuffer: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUCommandBuffer,
    loadWebGPU,
  ),
  GPUCommandEncoder: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUCommandEncoder,
    loadWebGPU,
  ),
  GPUCompilationInfo: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUCompilationInfo,
    loadWebGPU,
  ),
  GPUCompilationMessage: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUCompilationMessage,
    loadWebGPU,
  ),
  GPUComputePassEncoder: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUComputePassEncoder,
    loadWebGPU,
  ),
  GPUComputePipeline: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUComputePipeline,
    loadWebGPU,
  ),
  GPUDevice: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUDevice,
    loadWebGPU,
  ),
  GPUDeviceLostInfo: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUDeviceLostInfo,
    loadWebGPU,
  ),
  GPUError: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUError,
    loadWebGPU,
  ),
  GPUBindGroup: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUBindGroup,
    loadWebGPU,
  ),
  GPUBindGroupLayout: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUBindGroupLayout,
    loadWebGPU,
  ),
  GPUInternalError: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUInternalError,
    loadWebGPU,
  ),
  GPUPipelineError: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUPipelineError,
    loadWebGPU,
  ),
  GPUUncapturedErrorEvent: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUUncapturedErrorEvent,
    loadWebGPU,
  ),
  GPUPipelineLayout: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUPipelineLayout,
    loadWebGPU,
  ),
  GPUQueue: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUQueue,
    loadWebGPU,
  ),
  GPUQuerySet: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUQuerySet,
    loadWebGPU,
  ),
  GPUMapMode: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUMapMode,
    loadWebGPU,
  ),
  GPUOutOfMemoryError: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUOutOfMemoryError,
    loadWebGPU,
  ),
  GPURenderBundle: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPURenderBundle,
    loadWebGPU,
  ),
  GPURenderBundleEncoder: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPURenderBundleEncoder,
    loadWebGPU,
  ),
  GPURenderPassEncoder: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPURenderPassEncoder,
    loadWebGPU,
  ),
  GPURenderPipeline: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPURenderPipeline,
    loadWebGPU,
  ),
  GPUSampler: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUSampler,
    loadWebGPU,
  ),
  GPUShaderModule: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUShaderModule,
    loadWebGPU,
  ),
  GPUShaderStage: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUShaderStage,
    loadWebGPU,
  ),
  GPUSupportedFeatures: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUSupportedFeatures,
    loadWebGPU,
  ),
  GPUSupportedLimits: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUSupportedLimits,
    loadWebGPU,
  ),
  GPUTexture: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUTexture,
    loadWebGPU,
  ),
  GPUTextureView: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUTextureView,
    loadWebGPU,
  ),
  GPUTextureUsage: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUTextureUsage,
    loadWebGPU,
  ),
  GPUValidationError: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.GPUValidationError,
    loadWebGPU,
  ),
  WGSLLanguageFeatures: core.propNonEnumerableLazyLoaded(
    (webgpu) => webgpu.WGSLLanguageFeatures,
    loadWebGPU,
  ),
  Lock: core.propNonEnumerableLazyLoaded(
    (locks) => locks.Lock,
    loadLocks,
  ),
  LockManager: core.propNonEnumerableLazyLoaded(
    (locks) => locks.LockManager,
    loadLocks,
  ),
};

const unstableForWindowOrWorkerGlobalScope = { __proto__: null };
unstableForWindowOrWorkerGlobalScope[unstableIds.net] = {
  WebSocketStream: core.propNonEnumerableLazyLoaded(
    (wss) => wss.WebSocketStream,
    loadWebSocketStream,
  ),
  WebSocketError: core.propNonEnumerableLazyLoaded(
    (wss) => wss.WebSocketError,
    loadWebSocketStream,
  ),
  WebTransport: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransport,
    loadWebTransport,
  ),
  WebTransportBidirectionalStream: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransportBidirectionalStream,
    loadWebTransport,
  ),
  WebTransportDatagramDuplexStream: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransportDatagramDuplexStream,
    loadWebTransport,
  ),
  WebTransportReceiveStream: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransportReceiveStream,
    loadWebTransport,
  ),
  WebTransportSendGroup: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransportSendGroup,
    loadWebTransport,
  ),
  WebTransportSendStream: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransportSendStream,
    loadWebTransport,
  ),
  WebTransportError: core.propNonEnumerableLazyLoaded(
    (wt) => wt.WebTransportError,
    loadWebTransport,
  ),
};

unstableForWindowOrWorkerGlobalScope[unstableIds.webgpu] = {};

let _cssStyleSheetMod;
const loadCssStyleSheet = () =>
  _cssStyleSheetMod ??
    (_cssStyleSheetMod = core.loadExtScript(
      "ext:ende_web/18_css_stylesheet.js",
    ));
unstableForWindowOrWorkerGlobalScope[unstableIds.rawImports] = {
  CSSRule: core.propNonEnumerableLazyLoaded(
    (css) => css.CSSRule,
    loadCssStyleSheet,
  ),
  CSSStyleSheet: core.propNonEnumerableLazyLoaded(
    (css) => css.CSSStyleSheet,
    loadCssStyleSheet,
  ),
};

// Brands CryptoKeys that arrive by structured clone in a realm that never
// read `crypto.subtle`. Called when a runtime starts, not at snapshot time.
function registerCryptoBrand() {
  crypto.registerCryptoBrand();
}

export {
  assertGlobalReceiver,
  globalOperation,
  readonlyGlobalAttribute,
  registerCryptoBrand,
  replaceableGlobalAttribute,
  unstableForWindowOrWorkerGlobalScope,
  windowOrWorkerGlobalScope,
  windowSelfDescriptor,
  workerSelfDescriptor,
};
