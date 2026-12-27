// Copyright 2026 the Ende authors. MIT license.

//! In a file of its own, because it needs a process without other isolates, and
//! fails by ending the process.

use ende_core::JsRuntime;
use ende_core::JsRuntimeForSnapshot;
use ende_core::RuntimeOptions;

/// V8 has one read-only heap per process, which comes from the snapshot of the
/// first isolate. What our snapshots contain must fit to it.
#[tokio::test]
async fn isolates_with_and_without_a_snapshot_can_coexist() {
  let mut runtime = JsRuntimeForSnapshot::new(RuntimeOptions::default());
  runtime
    .execute_script(
      "a.js",
      "globalThis.f = function uniqueFunctionName() {
         return { uniquePropertyName: 'unique string value' };
       };",
    )
    .unwrap();
  let snapshot: &'static [u8] = Box::leak(runtime.snapshot());

  let mut without = JsRuntime::new(RuntimeOptions::default());
  let mut with = JsRuntime::new(RuntimeOptions {
    startup_snapshot: Some(snapshot),
    ..Default::default()
  });
  with
    .execute_script(
      "b.js",
      "if (f().uniquePropertyName !== 'unique string value') throw new Error();",
    )
    .unwrap();
  drop(with);
  without.execute_script("c.js", "[1].map(String)").unwrap();
}
