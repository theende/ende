// Copyright 2018-2026 the Deno authors. MIT license.

(function () {
const { core, primordials } = __bootstrap;
const {
  op_http_drop_response_native: opHttpDropResponseNative,
  op_http_new_response_native_headers: opHttpNewResponseNativeHeaders,
} = core.ops;
const webidl = core.loadExtScript("ext:ende_webidl/00_webidl.js");
const { createFilteredInspectProxy } = core.loadExtScript(
  "ext:ende_web/01_console.js",
);
const {
  byteLowerCase,
  HTTP_TAB_OR_SPACE,
  regexMatcher,
  serializeJSValueToJSONString,
} = core.loadExtScript("ext:ende_web/00_infra.js");
const { extractBody, mixinBody } = core.loadExtScript(
  "ext:ende_fetch/22_body.js",
);
const { getLocationHref } = core.loadExtScript("ext:ende_web/12_location.js");
const { extractMimeType } = core.loadExtScript("ext:ende_web/01_mimesniff.js");
const { URL } = core.loadExtScript("ext:ende_web/00_url.js");
const {
  fillHeaderList,
  getDecodeSplitHeader,
  guardFromHeaders,
  headersFromHeaderList,
} = core.loadExtScript("ext:ende_fetch/20_headers.js");
const { markNotSerializable } = core.loadExtScript(
  "ext:ende_web/13_message_port.js",
);
const {
  ArrayPrototypeFilter,
  ArrayPrototypeMap,
  ArrayPrototypePush,
  ObjectDefineProperties,
  ObjectHasOwn,
  ObjectPrototypeIsPrototypeOf,
  ObjectSetPrototypeOf,
  RangeError,
  RegExpPrototypeExec,
  SafeArrayIterator,
  SafeRegExp,
  Symbol,
  SymbolFor,
  SymbolIterator,
  TypeError,
  TypedArrayPrototypeGetSymbolToStringTag,
} = primordials;

const VCHAR = ["\x21-\x7E"];
const OBS_TEXT = ["\x80-\xFF"];

const REASON_PHRASE = [
  ...new SafeArrayIterator(HTTP_TAB_OR_SPACE),
  ...new SafeArrayIterator(VCHAR),
  ...new SafeArrayIterator(OBS_TEXT),
];
const REASON_PHRASE_MATCHER = regexMatcher(REASON_PHRASE);
const REASON_PHRASE_RE = new SafeRegExp(`^[${REASON_PHRASE_MATCHER}]*$`);

const SERVE_FAST_HEADER_NONE = 0;
const SERVE_FAST_HEADER_DEFAULT_TEXT = 1;
const SERVE_FAST_HEADER_CONTENT_TYPE = 2;
const _brand = webidl.brand;
// Passed to the constructor to make a Response without setting it up. Unlike
// the brand, it isn't stored on instances, so user code can't get it.
const _internalConstruct = Symbol("internal construct");

// it's slightly faster to cache these
const webidlConvertersBodyInitDomString =
  webidl.converters["BodyInit_DOMString?"];
const webidlConvertersUSVString = webidl.converters["USVString"];
const webidlConvertersUnsignedShort = webidl.converters["unsigned short"];
const webidlConvertersAny = webidl.converters["any"];
const webidlConvertersByteString = webidl.converters["ByteString"];
const webidlConvertersHeadersInit = webidl.converters["HeadersInit"];

/**
 * @typedef InnerResponse
 * @property {"basic" | "cors" | "default" | "error" | "opaque" | "opaqueredirect"} type
 * @property {() => string | null} url
 * @property {string[]} urlList
 * @property {number} status
 * @property {string} statusMessage
 * @property {[string, string][]} headerList
 * @property {null | typeof __window.bootstrap.fetchBody.InnerBody} body
 * @property {boolean} aborted
 * @property {boolean} [bodyDecoded] body was transparently decompressed by
 * fetch; `content-encoding`/`content-length`/`transfer-encoding` in
 * `headerList` describe the encoded wire body, not `body`
 * @property {string} [error]
 */

/**
 * @param {number} status
 * @returns {boolean}
 */
function nullBodyStatus(status) {
  return status === 101 || status === 204 || status === 205 || status === 304;
}

/**
 * @param {number} status
 * @returns {boolean}
 */
function redirectStatus(status) {
  return status === 301 || status === 302 || status === 303 ||
    status === 307 || status === 308;
}

/**
 * https://fetch.spec.whatwg.org/#concept-response-clone
 * @param {InnerResponse} response
 * @returns {InnerResponse}
 */
function cloneInnerResponse(response) {
  const urlList = [...new SafeArrayIterator(response.urlList)];
  const headerList = ArrayPrototypeMap(
    response.headerList,
    (x) => [x[0], x[1]],
  );

  let body = null;
  if (response.body !== null) {
    body = response.body.clone();
  }

  const cloned = newInnerResponse(response.status, response.statusMessage);
  cloned.type = response.type;
  cloned.body = body;
  cloned.headerList = headerList;
  cloned.urlList = urlList;
  cloned.aborted = response.aborted;
  cloned.bodyDecoded = response.bodyDecoded;
  return cloned;
}

// Every inner response record is one of these. Its prototype has no
// prototype, so a field read a record lacks can't reach a getter user code
// put on Object.prototype, which would receive the record as `this`. (A
// `__proto__: null` literal would do that too, but V8 gives those slow
// dictionary properties.)
class InnerResponseRecord {
  constructor(status, statusMessage) {
    this.type = "default";
    this.body = null;
    this.headerList = [];
    this.urlList = [];
    this.status = status;
    this.statusMessage = statusMessage;
    this.aborted = false;
    this.bodyDecoded = false;
  }

  url() {
    if (this.urlList.length == 0) return null;
    return this.urlList[this.urlList.length - 1];
  }
}
ObjectSetPrototypeOf(InnerResponseRecord.prototype, null);

/**
 * @returns {InnerResponse}
 */
function newInnerResponse(status = 200, statusMessage = "") {
  return new InnerResponseRecord(status, statusMessage);
}

/**
 * Header list of an inner response as it should be written when the response
 * is re-serialized (HTTP server response, cache storage). When `fetch`
 * transparently decompressed the body, the header list keeps the
 * `content-encoding`/`content-length`/`transfer-encoding` headers of the
 * encoded wire body per the fetch spec, but they don't describe the decoded
 * body being serialized, so they are dropped here.
 *
 * @param {InnerResponse} inner
 * @returns {[string, string][]}
 */
function wireHeaderList(inner) {
  if (!inner.bodyDecoded) {
    return inner.headerList;
  }
  return ArrayPrototypeFilter(inner.headerList, (header) => {
    const name = byteLowerCase(header[0]);
    return name !== "content-encoding" && name !== "content-length" &&
      name !== "transfer-encoding";
  });
}

function tryGetSingleContentTypeHeader(object) {
  if (
    typeof object !== "object" || object === null ||
    object[SymbolIterator] !== undefined || core.isProxy(object)
  ) {
    return null;
  }

  let contentType = undefined;
  let headerName = undefined;
  for (const key in object) {
    if (!ObjectHasOwn(object, key)) {
      continue;
    }
    if (headerName !== undefined) {
      return null;
    }
    if (
      key !== "content-type" && key !== "Content-Type" &&
      byteLowerCase(key) !== "content-type"
    ) {
      return null;
    }
    headerName = key;
    contentType = object[key];
  }

  if (headerName === undefined) {
    return null;
  }

  if (
    contentType !== "text/plain" &&
    contentType !== "text/plain;charset=UTF-8" &&
    contentType !== "application/json"
  ) {
    return null;
  }

  return contentType;
}

function tryFillSingleContentTypeHeader(list, object) {
  const contentType = tryGetSingleContentTypeHeader(object);
  if (contentType === null) {
    return false;
  }
  // Safe to bypass normal header validation: tryGetSingleContentTypeHeader()
  // accepts only the exact literal content-type values listed above.
  ArrayPrototypePush(list, ["content-type", contentType]);
  return true;
}

/**
 * @param {string} error
 * @returns {InnerResponse}
 */
function networkError(error) {
  const resp = newInnerResponse(0);
  resp.type = "error";
  resp.error = error;
  return resp;
}

/**
 * @returns {InnerResponse}
 */
function abortedNetworkError() {
  const resp = networkError("aborted");
  resp.aborted = true;
  return resp;
}

// Set by `Response`'s static block, which can reach its private fields.
let responseBody,
  isResponse,
  responseMimeType,
  responseHeaderList,
  responseHeaderGuard,
  responseHeaders,
  initializeResponseBase,
  setServeFastStatic,
  dropServeFastStatic,
  dropServeNativeResponse,
  takeServeNativeResponse,
  setServeNativeResponse,
  maybeSetServeFastStaticFromInner,
  maybeSetServeNativeFromInner,
  materializeLazyStaticBody,
  markMaterializedBodyConsumed,
  tryInitializeStaticResponseFast,
  initializeAResponse,
  initializeAResponseDefault,
  toInnerResponse,
  getInnerResponse,
  responseIsError,
  responseBodyUsed,
  getServeFastStatus,
  getServeFastBody,
  getServeFastHeaderKind,
  getServeFastContentType,
  markServeFastConsumed;

class Response {
  // Private fields, not symbol slots: `Object.getOwnPropertySymbols` would
  // hand user code the inner response record, and the state serve's fast
  // paths read, which it could then forge. They exist only on objects the
  // constructor ran for, so every Response is made with `new Response`.
  /** @type {InnerResponse} */
  #response;
  /** @type {Headers | null} */
  #headers;
  #headersGuard;
  #serveFastStatus;
  #serveFastBody;
  #serveFastHeaderKind;
  #serveFastContentType;
  #serveFastConsumed;
  #serveNativeResponse;
  #lazyStaticBody;
  #lazyStaticContentType;

  /**
   * @returns {Response}
   */
  static error() {
    const inner = newInnerResponse(0);
    inner.type = "error";
    const response = new Response(_internalConstruct);
    initializeResponseBase(response, inner, "immutable");
    maybeSetServeNativeFromInner(response);
    return response;
  }

  /**
   * @param {string} url
   * @param {number} status
   * @returns {Response}
   */
  static redirect(url, status = 302) {
    const prefix = "Failed to execute 'Response.redirect'";
    url = webidlConvertersUSVString(url, prefix, "Argument 1");
    status = webidlConvertersUnsignedShort(status, prefix, "Argument 2");

    const baseURL = getLocationHref();
    const parsedURL = new URL(url, baseURL);
    if (!redirectStatus(status)) {
      throw new RangeError(`Invalid redirect status code: ${status}`);
    }
    const inner = newInnerResponse(status);
    inner.type = "default";
    ArrayPrototypePush(inner.headerList, ["Location", parsedURL.href]);
    const response = new Response(_internalConstruct);
    initializeResponseBase(response, inner, "immutable");
    maybeSetServeNativeFromInner(response);
    return response;
  }

  /**
   * @param {any} data
   * @param {ResponseInit} init
   * @returns {Response}
   */
  static json(data = undefined, init = undefined) {
    const prefix = "Failed to execute 'Response.json'";
    data = webidlConvertersAny(data);
    const defaultInit = init === undefined || init === null;
    const str = serializeJSValueToJSONString(data);
    if (defaultInit) {
      const response = new Response(_internalConstruct);
      initializeResponseBase(response, newInnerResponse(), "response");
      response.#lazyStaticBody = str;
      response.#lazyStaticContentType = "application/json";
      setServeFastStatic(
        response,
        200,
        str,
        SERVE_FAST_HEADER_CONTENT_TYPE,
        "application/json",
      );
      return response;
    }
    init = webidlConvertersResponseInitFast(init, prefix, "Argument 2");

    const res = extractBody(str);
    res.contentType = "application/json";
    const response = new Response(_internalConstruct);
    initializeResponseBase(response, newInnerResponse(), "response");
    if (tryInitializeStaticResponseFast(response, init, res)) {
      return response;
    }
    initializeAResponse(response, init, res, prefix, "Argument 2");
    return response;
  }

  /**
   * @param {BodyInit | null} body
   * @param {ResponseInit} init
   */
  constructor(body = null, init = undefined) {
    if (body === _internalConstruct) {
      this[_brand] = _brand;
      return;
    }

    const prefix = "Failed to construct 'Response'";
    body = webidlConvertersBodyInitDomString(body, prefix, "Argument 1");
    const defaultInit = init === undefined || init === null;
    if (!defaultInit) {
      init = webidlConvertersResponseInitFast(init, prefix, "Argument 2");
    }

    this[_brand] = _brand;
    initializeResponseBase(this, newInnerResponse(), "response");

    let bodyWithType = null;
    if (body !== null) {
      if (defaultInit && typeof body === "string") {
        this.#lazyStaticBody = body;
        setServeFastStatic(
          this,
          200,
          body,
          SERVE_FAST_HEADER_DEFAULT_TEXT,
          null,
        );
        return;
      }
      bodyWithType = extractBody(body);
    }
    if (defaultInit) {
      initializeAResponseDefault(this, bodyWithType);
    } else {
      if (tryInitializeStaticResponseFast(this, init, bodyWithType)) {
        return;
      }
      initializeAResponse(this, init, bodyWithType, prefix, "Argument 2");
    }
  }

  /**
   * @returns {"basic" | "cors" | "default" | "error" | "opaque" | "opaqueredirect"}
   */
  get type() {
    webidl.assertBranded(this, ResponsePrototype);
    return this.#response.type;
  }

  /**
   * @returns {string}
   */
  get url() {
    webidl.assertBranded(this, ResponsePrototype);
    const url = this.#response.url();
    if (url === null) return "";
    const newUrl = new URL(url);
    newUrl.hash = "";
    return newUrl.href;
  }

  /**
   * @returns {boolean}
   */
  get redirected() {
    webidl.assertBranded(this, ResponsePrototype);
    return this.#response.urlList.length > 1;
  }

  /**
   * @returns {number}
   */
  get status() {
    webidl.assertBranded(this, ResponsePrototype);
    return this.#response.status;
  }

  /**
   * @returns {boolean}
   */
  get ok() {
    webidl.assertBranded(this, ResponsePrototype);
    const status = this.#response.status;
    return status >= 200 && status <= 299;
  }

  /**
   * @returns {string}
   */
  get statusText() {
    webidl.assertBranded(this, ResponsePrototype);
    return this.#response.statusMessage;
  }

  /**
   * @returns {Headers}
   */
  get headers() {
    webidl.assertBranded(this, ResponsePrototype);
    return responseHeaders(this);
  }

  /**
   * @returns {Response}
   */
  clone() {
    webidl.assertBranded(this, ResponsePrototype);
    materializeLazyStaticBody(this);
    const body = responseBody(this);
    if (body && body.unusable()) {
      throw new TypeError("Body is unusable");
    }
    const second = new Response(_internalConstruct);
    const newRes = cloneInnerResponse(this.#response);
    initializeResponseBase(second, newRes, responseHeaderGuard(this));
    return second;
  }

  static {
    // The body and MIME type the Body mixin reads. Not symbol getters on the
    // prototype: those would hand user code the InnerBody.
    responseBody = function (response) {
      const serveFastConsumed = response.#serveFastConsumed;
      materializeLazyStaticBody(response);
      if (serveFastConsumed) {
        markMaterializedBodyConsumed(response);
      }
      return response.#response.body;
    };

    isResponse = (object) => #response in object;

    responseMimeType = function (response) {
      const values = getDecodeSplitHeader(
        responseHeaderList(response),
        "Content-Type",
      );
      return extractMimeType(values);
    };

    /**
     * @param {Response} response
     * @returns {HeaderList}
     */
    responseHeaderList = function (response) {
      materializeLazyStaticBody(response);
      const lazyStaticContentType = response.#lazyStaticContentType;
      if (lazyStaticContentType !== null) {
        ArrayPrototypePush(response.#response.headerList, [
          "content-type",
          lazyStaticContentType,
        ]);
        response.#lazyStaticContentType = null;
      }
      return response.#response.headerList;
    };

    /**
     * @param {Response} response
     * @returns {"immutable" | "request" | "request-no-cors" | "response" | "none"}
     */
    responseHeaderGuard = function (response) {
      const headers = response.#headers;
      return headers === null
        ? response.#headersGuard
        : guardFromHeaders(headers);
    };

    /**
     * @param {Response} response
     * @returns {Headers}
     */
    responseHeaders = function (response) {
      dropServeNativeResponse(response);
      dropServeFastStatic(response);
      let headers = response.#headers;
      if (headers === null) {
        headers = headersFromHeaderList(
          responseHeaderList(response),
          response.#headersGuard,
        );
        response.#headers = headers;
      }
      return headers;
    };

    initializeResponseBase = function (response, inner, guard) {
      response.#response = inner;
      response.#headers = null;
      response.#headersGuard = guard;
      response.#serveFastStatus = 0;
      response.#serveFastBody = null;
      response.#serveFastHeaderKind = SERVE_FAST_HEADER_NONE;
      response.#serveFastContentType = null;
      response.#serveFastConsumed = false;
      response.#serveNativeResponse = null;
      response.#lazyStaticBody = null;
      response.#lazyStaticContentType = null;
    };

    setServeFastStatic = function (
      response,
      status,
      body,
      headerKind,
      contentType,
    ) {
      response.#serveFastStatus = status;
      response.#serveFastBody = body;
      response.#serveFastHeaderKind = headerKind;
      response.#serveFastContentType = contentType;
    };

    dropServeFastStatic = function (response) {
      response.#serveFastStatus = 0;
      response.#serveFastBody = null;
      response.#serveFastHeaderKind = SERVE_FAST_HEADER_NONE;
      response.#serveFastContentType = null;
    };

    dropServeNativeResponse = function (response) {
      const native = response.#serveNativeResponse;
      if (native === null || native === undefined) return;
      response.#serveNativeResponse = null;
      opHttpDropResponseNative?.(native);
    };

    // Detaches the native response from `response` without emptying it, for
    // serve to commit.
    takeServeNativeResponse = function (response) {
      const native = response.#serveNativeResponse;
      if (native === null || native === undefined) return null;
      response.#serveNativeResponse = null;
      return native;
    };

    setServeNativeResponse = function (response, native) {
      dropServeNativeResponse(response);
      if (native === null || native === undefined) return;
      response.#serveNativeResponse = native;
    };

    maybeSetServeFastStaticFromInner = function (response, body) {
      if (response.#response.status !== 200) return false;

      const headers = responseHeaderList(response);
      if (headers.length === 0) {
        setServeFastStatic(
          response,
          200,
          body,
          SERVE_FAST_HEADER_NONE,
          null,
        );
        return true;
      }

      if (
        headers.length === 1 && byteLowerCase(headers[0][0]) === "content-type"
      ) {
        const contentType = headers[0][1];
        setServeFastStatic(
          response,
          200,
          body,
          contentType === "text/plain;charset=UTF-8"
            ? SERVE_FAST_HEADER_DEFAULT_TEXT
            : SERVE_FAST_HEADER_CONTENT_TYPE,
          contentType,
        );
        return true;
      }

      return false;
    };

    maybeSetServeNativeFromInner = function (response) {
      if (response.#response.status === 0) return;
      if (response.#response.body === null) {
        return;
      }

      const body = response.#response.body.streamOrStatic?.body;
      if (
        typeof body !== "string" &&
        TypedArrayPrototypeGetSymbolToStringTag(body) !== "Uint8Array"
      ) {
        return;
      }
      if (maybeSetServeFastStaticFromInner(response, body)) {
        return;
      }
      setServeNativeFromHeaders(
        response,
        response.#response.status,
        body,
        responseHeaderList(response),
      );
    };

    materializeLazyStaticBody = function (response) {
      const lazyStaticBody = response.#lazyStaticBody;
      if (lazyStaticBody === null || lazyStaticBody === undefined) return;

      dropServeNativeResponse(response);
      const { body, contentType } = extractBody(lazyStaticBody);
      const lazyStaticContentType = response.#lazyStaticContentType;
      response.#response.body = body;
      if (lazyStaticContentType !== null || contentType !== null) {
        ArrayPrototypePush(response.#response.headerList, [
          "Content-Type",
          lazyStaticContentType ?? contentType,
        ]);
      }
      response.#lazyStaticBody = null;
      response.#lazyStaticContentType = null;
    };

    markMaterializedBodyConsumed = function (response) {
      const body = response.#response.body;
      const streamOrStatic = body?.streamOrStatic;
      if (streamOrStatic?.consumed === false) {
        streamOrStatic.consumed = true;
      }
    };

    tryInitializeStaticResponseFast = function (response, init, bodyWithType) {
      if (
        bodyWithType === null || init.status !== 200 || init.statusText !== ""
      ) {
        return false;
      }

      const { body, contentType } = bodyWithType;
      const staticBody = body.streamOrStatic?.body;
      if (
        typeof staticBody !== "string" &&
        TypedArrayPrototypeGetSymbolToStringTag(staticBody) !== "Uint8Array"
      ) {
        return false;
      }

      let serveContentType = contentType;
      if (init.headers !== undefined) {
        serveContentType = tryGetSingleContentTypeHeader(init.headers);
        if (serveContentType === null) {
          return false;
        }
        response.#lazyStaticContentType = serveContentType;
      } else if (contentType !== null) {
        response.#lazyStaticContentType = contentType;
      }

      response.#response.body = body;
      if (serveContentType === null) {
        setServeFastStatic(
          response,
          200,
          staticBody,
          SERVE_FAST_HEADER_NONE,
          null,
        );
      } else {
        setServeFastStatic(
          response,
          200,
          staticBody,
          serveContentType === "text/plain;charset=UTF-8"
            ? SERVE_FAST_HEADER_DEFAULT_TEXT
            : SERVE_FAST_HEADER_CONTENT_TYPE,
          serveContentType,
        );
      }
      return true;
    };

    /**
     * https://fetch.spec.whatwg.org#initialize-a-response
     * @param {Response} response
     * @param {ResponseInit} init
     * @param {{ body: fetchBody.InnerBody, contentType: string | null } | null} bodyWithType
     */
    initializeAResponse = function (
      response,
      init,
      bodyWithType,
      prefix,
      context,
    ) {
      // 1.
      if ((init.status < 200 || init.status > 599) && init.status != 101) {
        throw new RangeError(
          `The status provided (${init.status}) is not equal to 101 and outside the range [200, 599]`,
        );
      }

      // 2.
      if (
        init.statusText &&
        RegExpPrototypeExec(REASON_PHRASE_RE, init.statusText) === null
      ) {
        throw new TypeError(
          `Invalid status text: "${init.statusText}"`,
        );
      }

      // 3.
      response.#response.status = init.status;

      // 4.
      response.#response.statusMessage = init.statusText;
      // 5.
      if (init.headers !== undefined) {
        const list = responseHeaderList(response);
        if (
          !tryFillSingleContentTypeHeader(
            list,
            init.headers,
          )
        ) {
          fillHeaderList(
            list,
            init.headers,
            prefix,
            context,
          );
        }
      }

      // 6.
      if (bodyWithType !== null) {
        if (nullBodyStatus(response.#response.status)) {
          throw new TypeError(
            "Response with null body status cannot have body",
          );
        }

        const { body, contentType } = bodyWithType;
        response.#response.body = body;

        if (contentType !== null) {
          const list = responseHeaderList(response);
          let hasContentType = false;
          for (let i = 0; i < list.length; i++) {
            if (byteLowerCase(list[i][0]) === "content-type") {
              hasContentType = true;
              break;
            }
          }
          if (!hasContentType) {
            ArrayPrototypePush(list, ["Content-Type", contentType]);
          }
        }
      }
      maybeSetServeNativeFromInner(response);
    };

    /**
     * @param {Response} response
     * @param {{ body: fetchBody.InnerBody, contentType: string | null } | null} bodyWithType
     */
    initializeAResponseDefault = function (response, bodyWithType) {
      if (bodyWithType === null) {
        maybeSetServeNativeFromInner(response);
        return;
      }

      const { body, contentType } = bodyWithType;
      response.#response.body = body;
      const staticBody = body.streamOrStatic?.body;
      if (contentType !== null) {
        ArrayPrototypePush(response.#response.headerList, [
          "Content-Type",
          contentType,
        ]);
        if (
          typeof staticBody === "string" ||
          TypedArrayPrototypeGetSymbolToStringTag(staticBody) === "Uint8Array"
        ) {
          if (contentType === "text/plain;charset=UTF-8") {
            setServeFastStatic(
              response,
              200,
              staticBody,
              SERVE_FAST_HEADER_DEFAULT_TEXT,
              null,
            );
          } else {
            setServeFastStatic(
              response,
              200,
              staticBody,
              SERVE_FAST_HEADER_CONTENT_TYPE,
              contentType,
            );
          }
        }
      } else if (
        typeof staticBody === "string" ||
        TypedArrayPrototypeGetSymbolToStringTag(staticBody) === "Uint8Array"
      ) {
        setServeFastStatic(
          response,
          200,
          staticBody,
          SERVE_FAST_HEADER_NONE,
          null,
        );
      }
    };

    /**
     * @param {Response} response
     * @returns {InnerResponse | undefined}
     */
    toInnerResponse = function (response) {
      const inner = getInnerResponse(response);
      if (inner === undefined) {
        return undefined;
      }
      responseHeaderList(response);
      return inner;
    };

    /**
     * Undefined for an object the Response constructor didn't run for, such
     * as `Object.create(Response.prototype)`.
     * @param {Response} response
     * @returns {InnerResponse | undefined}
     */
    getInnerResponse = function (response) {
      return typeof response === "object" && response !== null &&
          #response in response
        ? response.#response
        : undefined;
    };

    /**
     * @param {Response} response
     * @returns {boolean}
     */
    responseIsError = function (response) {
      webidl.assertBranded(response, ResponsePrototype);
      return response.#response.type === "error";
    };

    /**
     * @param {Response} response
     * @returns {boolean}
     */
    responseBodyUsed = function (response) {
      if (response.#serveFastConsumed) return true;
      if (
        response.#lazyStaticBody !== null &&
        response.#lazyStaticBody !== undefined
      ) {
        return false;
      }
      materializeLazyStaticBody(response);
      const body = response.#response.body;
      if (body !== null) {
        try {
          return body.consumed();
        } catch (_) {
          // Request is closed.
          return true;
        }
      }
      return false;
    };

    getServeFastStatus = (response) => response.#serveFastStatus;
    getServeFastBody = (response) => response.#serveFastBody;
    getServeFastHeaderKind = (response) => response.#serveFastHeaderKind;
    getServeFastContentType = (response) => response.#serveFastContentType;
    markServeFastConsumed = (response) => {
      response.#serveFastConsumed = true;
    };
  }

  [SymbolFor("Deno.privateCustomInspect")](inspect, inspectOptions) {
    return inspect(
      createFilteredInspectProxy({
        object: this,
        evaluate: ObjectPrototypeIsPrototypeOf(ResponsePrototype, this),
        keys: [
          "body",
          "bodyUsed",
          "headers",
          "ok",
          "redirected",
          "status",
          "statusText",
          "url",
        ],
      }),
      inspectOptions,
    );
  }
}

webidl.configureInterface(Response);
ObjectDefineProperties(Response, {
  json: { __proto__: null, enumerable: true },
  redirect: { __proto__: null, enumerable: true },
  error: { __proto__: null, enumerable: true },
});
const ResponsePrototype = Response.prototype;
markNotSerializable(ResponsePrototype);
mixinBody(ResponsePrototype, responseBody, responseMimeType, isResponse);

webidl.converters["Response"] = webidl.createInterfaceConverter(
  "Response",
  ResponsePrototype,
);
const webidlConvertersResponseInit = webidl.converters["ResponseInit"] = webidl
  .createDictionaryConverter(
    "ResponseInit",
    [{
      key: "status",
      defaultValue: 200,
      converter: webidlConvertersUnsignedShort,
    }, {
      key: "statusText",
      defaultValue: "",
      converter: webidlConvertersByteString,
    }, {
      key: "headers",
      converter: webidlConvertersHeadersInit,
    }],
  );
const webidlConvertersResponseInitFast = webidl
  .converters["ResponseInit_fast"] = function (
    init,
    prefix,
    context,
    opts,
  ) {
    if (init === undefined || init === null) {
      return { status: 200, statusText: "", headers: undefined };
    }
    // Fast path, if not a proxy
    if (typeof init === "object" && !core.isProxy(init)) {
      // Not a proxy fast path
      const status = init.status !== undefined
        ? webidlConvertersUnsignedShort(init.status)
        : 200;
      const statusText = init.statusText !== undefined
        ? webidlConvertersByteString(init.statusText)
        : "";
      return { status, statusText, headers: init.headers };
    }
    // Slow default path
    return webidlConvertersResponseInit(init, prefix, context, opts);
  };

function setServeNativeFromHeaders(response, status, body, headers) {
  if (opHttpNewResponseNativeHeaders === undefined) return;
  const native = opHttpNewResponseNativeHeaders(body, status, headers);
  setServeNativeResponse(response, native);
}

/**
 * @param {InnerResponse} inner
 * @param {"request" | "immutable" | "request-no-cors" | "response" | "none"} guard
 * @returns {Response}
 */
function fromInnerResponse(inner, guard) {
  const response = new Response(_internalConstruct);
  initializeResponseBase(response, inner, guard);
  return response;
}

return {
  abortedNetworkError,
  fromInnerResponse,
  networkError,
  newInnerResponse,
  nullBodyStatus,
  redirectStatus,
  Response,
  responseBodyUsed,
  responseIsError,
  ResponsePrototype,
  dropServeNativeResponse,
  getInnerResponse,
  getServeFastBody,
  getServeFastContentType,
  getServeFastHeaderKind,
  getServeFastStatus,
  markServeFastConsumed,
  takeServeNativeResponse,
  SERVE_FAST_HEADER_CONTENT_TYPE,
  SERVE_FAST_HEADER_DEFAULT_TEXT,
  SERVE_FAST_HEADER_NONE,
  toInnerResponse,
  wireHeaderList,
};
})();
