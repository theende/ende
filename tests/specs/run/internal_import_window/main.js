// Only the outcome of each import is printed: nothing it returns is used.
// The evalContext line is what this guards (an internal name used to make the
// import trusted during a lazy load). The flag clearing on its own is covered
// by test_lazy_loaded_esm_drains_microtasks_without_trusting_internal_referrers
// in libs/core/modules/tests.rs.
const core = Ende[Ende.internal].core;
const order = [];

function outcome(promise) {
  return promise.then(
    () => "imported",
    (e) => `refused: ${e.constructor.name}: ${e.message}`,
  );
}

function importViaEvalContext() {
  try {
    const [result, error] = core.evalContext(
      'import("ext:core/ops")',
      "ext:internal_import_window.js",
    );
    if (error !== null) throw error.thrown;
    return outcome(result);
  } catch (e) {
    return outcome(Promise.reject(e));
  }
}

// A timer callback, not top-level code: top-level evaluation skips the drain.
setTimeout(async () => {
  let direct;
  let viaEvalContext;
  Promise.resolve().then(() => {
    order.push("reaction");
    direct = outcome(import("ext:core/ops"));
    viaEvalContext = importViaEvalContext();
  });
  WebSocket;
  order.push("lazy load returned");

  console.log(order.join(", "));
  console.log("direct:", await direct);
  console.log("evalContext:", await viaEvalContext);
});
