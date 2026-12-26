// Copyright 2026 the Ende authors. MIT license.
"use strict";

// `import.meta.hot`, with the behaviour of Vite's. Only runs with
// `RuntimeOptions::hmr`, when a module first uses `import.meta`: it isn't part
// of the snapshot. Which modules to update, and when to call what is returned
// here, is up to `modules/map/hot.rs`. (Ende only.)
(({ primordials }, { canonicalName, invalidate, isCurrent, resolve }) => {
  const {
    ArrayIsArray,
    ArrayPrototypeFilter,
    ArrayPrototypeIncludes,
    ArrayPrototypeMap,
    ArrayPrototypePush,
    DateNow,
    Error,
    MapPrototypeDelete,
    MapPrototypeGet,
    MapPrototypeHas,
    MapPrototypeSet,
    ObjectKeys,
    ReflectApply,
    SafeArrayIterator,
    SafeMap,
    SafeMapIterator,
    SafePromiseAll,
    String,
  } = primordials;

  // What each copy of a module registered, by module id. A reload makes a new
  // copy with a new id, so undoing it brings back the callbacks and listeners
  // of the old copy without any work here: `isCurrent` is true for it again.
  const copies = new SafeMap();
  // `hot.data`, by path: copies share it.
  const dataByPath = new SafeMap();
  // In the order they were added: { id, event, callback }.
  let listeners = [];
  // The module whose `invalidate()` the running accept callbacks are due to.
  let firstInvalidatedBy;

  function report(...args) {
    try {
      // The app's console, which it may have replaced. As in Vite.
      globalThis.console.error(...new SafeArrayIterator(args));
    } catch {
      // There is nowhere else to report it.
    }
  }

  // Calls a function of the app. Never rejects, so that an error in one can't
  // leave an update half done.
  async function run(callback, ...args) {
    try {
      await ReflectApply(callback, undefined, args);
    } catch (error) {
      report(error);
    }
  }

  function notify(event, payload) {
    const called = ArrayPrototypeFilter(
      listeners,
      (listener) => listener.event === event && isCurrent(listener.id),
    );
    return SafePromiseAll(
      ArrayPrototypeMap(called, ({ callback }) => run(callback, payload)),
    );
  }

  class HotContext {
    #copy;

    constructor(copy) {
      this.#copy = copy;
    }

    get data() {
      return MapPrototypeGet(dataByPath, this.#copy.path);
    }

    accept(deps, callback) {
      const copy = this.#copy;
      if (typeof deps === "function" || !deps) {
        ArrayPrototypePush(copy.callbacks, {
          self: true,
          deps: [copy.path],
          fn: (modules) => deps?.(modules[0]),
        });
      } else if (typeof deps === "string") {
        ArrayPrototypePush(copy.callbacks, {
          deps: [resolve(deps, copy.path)],
          fn: (modules) => callback?.(modules[0]),
        });
      } else if (ArrayIsArray(deps)) {
        ArrayPrototypePush(copy.callbacks, {
          deps: ArrayPrototypeMap(
            deps,
            (dep) => resolve(String(dep), copy.path),
          ),
          fn: (modules) => callback?.(modules),
        });
      } else {
        throw new Error("Invalid import.meta.hot.accept() usage");
      }
    }

    acceptExports(exportNames, callback) {
      const copy = this.#copy;
      ArrayPrototypePush(copy.callbacks, {
        exports: typeof exportNames === "string"
          ? [exportNames]
          : ArrayPrototypeMap(exportNames, String),
        deps: [copy.path],
        fn: (modules) => callback?.(modules[0]),
      });
    }

    dispose(callback) {
      this.#copy.dispose = callback;
    }

    prune(callback) {
      this.#copy.prune = callback;
    }

    // Does nothing in Vite either.
    decline() {}

    invalidate(message) {
      // Usually called by an accept callback, which belongs to the old copy.
      const { path } = this.#copy;
      const first = firstInvalidatedBy ?? path;
      notify("vite:invalidate", { path, message, firstInvalidatedBy: first });
      invalidate(path, first, message === undefined ? "" : String(message));
    }

    on(event, callback) {
      ArrayPrototypePush(listeners, { id: this.#copy.id, event, callback });
    }

    off(event, callback) {
      listeners = ArrayPrototypeFilter(
        listeners,
        (listener) =>
          listener.event !== event || listener.callback !== callback,
      );
    }

    // There is no server to send anything to.
    send() {}
  }

  function createCopy(id, path) {
    const copy = {
      id,
      path,
      callbacks: [],
      dispose: undefined,
      prune: undefined,
    };
    MapPrototypeSet(copies, id, copy);
    return copy;
  }

  // Calls the `dispose` or `prune` callbacks of modules, awaiting all.
  function cleanUp(ids, kind) {
    const running = [];
    for (const id of new SafeArrayIterator(ids)) {
      const copy = MapPrototypeGet(copies, id);
      if (copy?.[kind]) {
        ArrayPrototypePush(
          running,
          run(copy[kind], MapPrototypeGet(dataByPath, copy.path)),
        );
      }
    }
    return SafePromiseAll(running);
  }

  // The update between `before` and `after`: { payload, first, updates, calls }.
  let current;

  return {
    __proto__: null,

    createContext(id, path) {
      if (!MapPrototypeHas(dataByPath, path)) {
        MapPrototypeSet(dataByPath, path, {});
      }
      return new HotContext(createCopy(id, path));
    },

    // What the current copies accept, for finding the boundaries.
    accepted() {
      const result = [];
      for (const { 1: copy } of new SafeMapIterator(copies)) {
        if (copy.callbacks.length === 0 || !isCurrent(copy.id)) {
          continue;
        }
        const info = {
          id: copy.id,
          path: copy.path,
          self: false,
          deps: [],
          exports: undefined,
        };
        for (const callback of new SafeArrayIterator(copy.callbacks)) {
          if (callback.self) {
            info.self = true;
          } else if (callback.exports) {
            info.exports ??= [];
            ArrayPrototypePush(
              info.exports,
              ...new SafeArrayIterator(callback.exports),
            );
          } else {
            ArrayPrototypePush(
              info.deps,
              ...new SafeArrayIterator(
                ArrayPrototypeMap(callback.deps, canonicalName),
              ),
            );
          }
        }
        ArrayPrototypePush(result, info);
      }
      return result;
    },

    notify,

    // To be called when the new code is ready to run, or is known not to be.
    // `updates` are `[boundary id, boundary path, accepted path]`s in order.
    before(updates, first) {
      const timestamp = DateNow();
      const payload = {
        type: "update",
        updates: ArrayPrototypeMap(updates, ({ 1: path, 2: acceptedPath }) => ({
          type: "js-update",
          timestamp,
          path,
          acceptedPath,
          firstInvalidatedBy: first,
        })),
      };
      current = { payload, first, updates, calls: [] };
      return notify("vite:beforeUpdate", payload);
    },

    // To be called after `before`, even if a listener never settled.
    dispose(ids) {
      const { updates, calls } = current;
      // The new code must not add to these, so they are collected now.
      for (
        const { 0: id, 2: acceptedPath } of new SafeArrayIterator(updates)
      ) {
        const copy = MapPrototypeGet(copies, id);
        for (const { deps, fn } of new SafeArrayIterator(copy.callbacks)) {
          const isUpdated = ArrayPrototypeMap(
            deps,
            (dep) => canonicalName(dep) === acceptedPath,
          );
          if (ArrayPrototypeIncludes(isUpdated, true)) {
            ArrayPrototypePush(calls, { acceptedPath, isUpdated, fn });
          }
        }
      }
      return cleanUp(ids, "dispose");
    },

    // To be called as soon as the new code has run, before anything else can,
    // or when it failed. `replaced` are `[old id, new id, path]`s, `modules`
    // `[accepted path, namespace]`s, `goneIds` the modules that the new code
    // doesn't load any more, and `error` is what to print, if any.
    async after(replaced, modules, goneIds, error) {
      // The last disposer stays until the module sets another, even if the new
      // copy sets none. As in Vite.
      for (
        const { 0: oldId, 1: newId, 2: path } of new SafeArrayIterator(replaced)
      ) {
        const old = MapPrototypeGet(copies, oldId);
        if (old?.dispose || old?.prune) {
          const copy = MapPrototypeGet(copies, newId) ??
            createCopy(newId, path);
          copy.dispose ??= old.dispose;
          copy.prune ??= old.prune;
        }
      }
      forgetOldCopies(goneIds);

      const { payload, first, calls } = current;
      current = undefined;
      if (error !== undefined) {
        report(error.stack);
        // Not awaited, because the callbacks below don't depend on it.
        notify("vite:error", { type: "error", err: error });
      }

      const namespaces = new SafeMap();
      for (const { 0: path, 1: namespace } of new SafeArrayIterator(modules)) {
        MapPrototypeSet(namespaces, path, namespace);
      }
      // Not awaited, as in Vite, but errors are reported whenever they happen.
      for (
        const { acceptedPath, isUpdated, fn } of new SafeArrayIterator(calls)
      ) {
        const namespace = MapPrototypeGet(namespaces, acceptedPath);
        firstInvalidatedBy = first;
        run(
          fn,
          ArrayPrototypeMap(
            isUpdated,
            (updated) => updated ? namespace : undefined,
          ),
        );
        firstInvalidatedBy = undefined;
      }
      await notify("vite:afterUpdate", payload);
    },

    // Whether anything needs to be done when the module goes away.
    needsPrune(id) {
      const copy = MapPrototypeGet(copies, id);
      if (copy === undefined) {
        return false;
      }
      return copy.dispose !== undefined || copy.prune !== undefined ||
        ObjectKeys(MapPrototypeGet(dataByPath, copy.path) ?? {}).length > 0 ||
        ArrayPrototypeFilter(listeners, (l) => l.id === id).length > 0;
    },

    async prune(ids) {
      await cleanUp(ids, "dispose");
      await cleanUp(ids, "prune");
      for (const id of new SafeArrayIterator(ids)) {
        const copy = MapPrototypeGet(copies, id);
        MapPrototypeDelete(dataByPath, copy.path);
      }
      forgetOldCopies([]);
    },

    report,
  };

  function forgetOldCopies(except) {
    for (const { 0: id } of new SafeMapIterator(copies)) {
      if (!isCurrent(id) && !ArrayPrototypeIncludes(except, id)) {
        MapPrototypeDelete(copies, id);
      }
    }
    listeners = ArrayPrototypeFilter(listeners, ({ id }) => isCurrent(id));
  }
});
