// Copyright 2026 the Ende authors. MIT license.

//! `import.meta.hot`. What Vite does is in its `src/shared/hmr.ts` and
//! `src/node/server/hmr.ts`.

use std::task::Context;

use futures::FutureExt;

use super::tests::ReloadTest;
use super::tests::file_url;
use crate::HotUpdate;

/// Collects what is printed as an error, one line each.
const SETUP: &str = "
  globalThis.errors = [];
  console.error = (...args) =>
    errors.push(String(args[0]?.message ?? args[0]).split('\\n')[0]);
  globalThis.sleep = async (n) => { while (n--) await null; };
";

struct HotTest(ReloadTest);

impl HotTest {
  /// Runs `main.js`.
  async fn new(sources: &[(&str, &str)]) -> Self {
    let mut test = ReloadTest::new(sources);
    test.runtime.execute_script("setup.js", SETUP).unwrap();
    test.run_main().await;
    let mut test = Self(test);
    test.take_log().await;
    test
  }

  /// Edits files and applies that as one update.
  async fn save(&mut self, files: &[(&str, &str)]) -> HotUpdate {
    for (name, code) in files {
      self.0.edit(name, code);
    }
    let names: Vec<_> = files.iter().map(|(name, _)| *name).collect();
    self.apply(&names).await
  }

  async fn apply(&mut self, names: &[&str]) -> HotUpdate {
    let changed: Vec<_> = names.iter().map(|name| file_url(name)).collect();
    self.0.runtime.apply_hot_update(&changed).await.unwrap()
  }

  async fn take_log(&mut self) -> String {
    self.0.take_log().await
  }

  async fn take_errors(&mut self) -> String {
    self.0.eval("errors.splice(0).join('; ')").await
  }

  fn run(&mut self, code: &'static str) {
    self.0.runtime.execute_script("run.js", code).unwrap();
  }

  /// Runs the event loop until it would wait.
  fn poll(&mut self) {
    let mut context = Context::from_waker(std::task::Waker::noop());
    for _ in 0..3 {
      let _ = self
        .0
        .runtime
        .poll_event_loop(&mut context, Default::default());
    }
  }
}

fn updated(names: &[&str]) -> HotUpdate {
  HotUpdate::Updated(names.iter().map(|name| file_url(name)).collect())
}

#[track_caller]
fn assert_restart(update: HotUpdate, expected: &str) {
  match update {
    HotUpdate::Restart { reason } => {
      assert!(reason.contains(expected), "{reason}")
    }
    other => panic!("{other:?}"),
  }
}

// The rows of the table in the plan.

#[tokio::test]
async fn accept_self_gets_the_new_module() {
  fn source(v: u32) -> String {
    format!(
      "export const v = {v}; log.push('run{v}');
       import.meta.hot.accept((m) => log.push('cb{v}', m.v, m[Symbol.toStringTag]));"
    )
  }
  let mut test =
    HotTest::new(&[("./main.js", "import './a.js';"), ("./a.js", &source(1))])
      .await;
  let update = test.save(&[("./a.js", &source(2))]).await;
  assert_eq!(update, updated(&["./a.js"]));
  // The callback of the old copy is the one that is called.
  assert_eq!(test.take_log().await, "run2 cb1 2 Module");
  // The new copy accepts the next update, and the old one doesn't any more.
  test.save(&[("./a.js", &source(3))]).await;
  assert_eq!(test.take_log().await, "run3 cb2 3 Module");
  assert_eq!(test.take_errors().await, "");
}

#[tokio::test]
async fn accept_dependency_gets_the_new_module() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './b.js'; log.push('main');
       import.meta.hot.accept('./b.js', (m) => log.push('cb', m.v));",
    ),
    ("./b.js", "export const v = 1;"),
  ])
  .await;
  for v in ["2", "3"] {
    let source = format!("export const v = {v}; log.push('b');");
    let update = test.save(&[("./b.js", &source)]).await;
    assert_eq!(update, updated(&["./b.js"]));
    assert_eq!(test.take_log().await, format!("b cb {v}"));
  }
}

/// One slot for each dependency, and one call for each that was updated, even
/// if several were updated together.
#[tokio::test]
async fn accept_several_dependencies() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; import './b.js'; import './c.js';
       import.meta.hot.accept(['./a.js', './b.js', './c.js'], (mods) =>
         log.push(mods.map((m) => m?.v ?? '-').join()));",
    ),
    ("./a.js", "export const v = 'a1';"),
    ("./b.js", "export const v = 'b1';"),
    ("./c.js", "export const v = 'c1';"),
  ])
  .await;
  test.save(&[("./b.js", "export const v = 'b2';")]).await;
  assert_eq!(test.take_log().await, "-,b2,-");
  test
    .save(&[
      ("./a.js", "export const v = 'a3';"),
      ("./c.js", "export const v = 'c3';"),
    ])
    .await;
  assert_eq!(test.take_log().await, "a3,-,- -,-,c3");
}

#[tokio::test]
async fn accepted_dependency_runs_again_when_its_own_dependency_changes() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './b.js'; import.meta.hot.accept('./b.js', (m) => log.push('cb', m.b));",
    ),
    (
      "./b.js",
      "import { c } from './c.js'; log.push('b'); export const b = 'b' + c;",
    ),
    ("./c.js", "export const c = 1;"),
  ])
  .await;
  let update = test
    .save(&[("./c.js", "log.push('c'); export const c = 2;")])
    .await;
  assert_eq!(update, updated(&["./b.js", "./c.js"]));
  assert_eq!(test.take_log().await, "c b cb b2");
}

#[tokio::test]
async fn self_accepting_importer_runs_again() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './b.js'; log.push('main');"),
    (
      "./b.js",
      "import { c } from './c.js'; log.push('b'); export const b = 'b' + c;
       import.meta.hot.accept((m) => log.push('cb', m.b));",
    ),
    ("./c.js", "export const c = 1;"),
  ])
  .await;
  test.save(&[("./c.js", "export const c = 2;")]).await;
  assert_eq!(test.take_log().await, "b cb b2");
}

#[tokio::test]
async fn invalidate_carries_on_to_the_importers() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './top.js'; log.push('main');"),
    (
      "./top.js",
      "import { mid } from './mid.js'; log.push('top');
       export const top = 'top' + mid;
       import.meta.hot.accept((m) => log.push('topCb', m.top));",
    ),
    (
      "./mid.js",
      "import { a } from './a.js'; log.push('mid');
       export const mid = 'mid' + a;
       import.meta.hot.accept((m) => {
         log.push('midCb'); import.meta.hot.invalidate('not me');
       });",
    ),
    (
      "./a.js",
      "export const a = 1;
       import.meta.hot.accept(() => {
         log.push('aCb'); import.meta.hot.invalidate();
       });
       import.meta.hot.on('vite:invalidate', (e) => log.push(
         [e.path, e.message, e.firstInvalidatedBy].join().replaceAll('file:///', '')));",
    ),
  ])
  .await;
  let update = test
    .save(&[(
      "./a.js",
      "export const a = 2; import.meta.hot.accept(); log.push('a');
       import.meta.hot.on('vite:invalidate', (e) => log.push(
         [e.path, e.message, e.firstInvalidatedBy].join().replaceAll('file:///', '')));",
    )])
    .await;
  assert_eq!(update, updated(&["./a.js", "./mid.js", "./top.js"]));
  // Each module runs once: the importers get the copy that is there.
  assert_eq!(
    test.take_log().await,
    "a aCb a.js,,a.js mid midCb mid.js,not me,a.js top topCb topmid2"
  );
}

#[tokio::test]
async fn on_and_off() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js'; import './other.js';"),
    ("./a.js", "import.meta.hot.accept(() => log.push('cb'));"),
    (
      "./other.js",
      "const hot = import.meta.hot;
       const seen = (name) => (e) => log.push(
         name, e.type, e.updates.map((u) => `${u.type}:${u.path}:${u.acceptedPath}`).join());
       hot.on('vite:beforeUpdate', seen('before'));
       hot.on('vite:afterUpdate', seen('after'));
       globalThis.off = () => { hot.off('vite:beforeUpdate', extra); };
       const extra = () => log.push('extra');
       hot.on('vite:beforeUpdate', extra);
       hot.send('my:event', 1);",
    ),
  ])
  .await;
  // The listeners aren't in the module that changed.
  let source = "import.meta.hot.accept(() => log.push('cb'));";
  test.save(&[("./a.js", source)]).await;
  let payload = "update js-update:file:///a.js:file:///a.js";
  assert_eq!(
    test.take_log().await,
    format!("before {payload} extra cb after {payload}")
  );
  test.run("off()");
  test.save(&[("./a.js", source)]).await;
  assert_eq!(
    test.take_log().await,
    format!("before {payload} cb after {payload}")
  );
}

#[tokio::test]
async fn every_accept_callback_runs_but_only_the_last_disposer() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "const hot = import.meta.hot;
       hot.accept(() => log.push('cb1')); hot.accept(() => log.push('cb2'));
       hot.dispose(() => log.push('dispose1'));
       hot.dispose(() => log.push('dispose2'));
       hot.prune(() => log.push('prune'));
       hot.decline();",
    ),
  ])
  .await;
  let update = test.save(&[("./a.js", "log.push('a');")]).await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, "dispose2 a cb1 cb2");
}

#[tokio::test]
async fn failed_update_keeps_the_old_module() {
  const SOURCE: &str = "export const v = 1; let n = 0;
    globalThis.count = () => ++n;
    const hot = import.meta.hot;
    hot.accept((m) => log.push('cb', m?.v));
    hot.dispose((data) => { log.push('dispose'); data.n = n; });
    hot.on('vite:error', (e) => log.push(e.type, e.err.message.includes('a.js')));
    hot.on('vite:afterUpdate', () => log.push('after'));";
  for (broken, error, log) in [
    // It is known not to work before the disposer would run.
    ("export const v = ;", "SyntaxError", ""),
    ("import './missing.js';", "not found", ""),
    ("import { nope } from './shared.js';", "nope", ""),
    // The disposer had to run first.
    ("throw new Error('broken');", "broken", "dispose "),
    (
      "await null; throw new Error('broken');",
      "broken",
      "dispose ",
    ),
    (
      "await new Promise(() => {});",
      "Promise resolution is still pending",
      "dispose ",
    ),
  ] {
    // The new copy registers things too, which must not stay.
    let broken = format!(
      "{broken}; import.meta.hot.accept(() => log.push('wrong'));
       import.meta.hot.on('vite:afterUpdate', () => log.push('wrong'));"
    );
    let registers_first = format!(
      "import.meta.hot.accept(() => log.push('wrong'));
       import.meta.hot.dispose(() => log.push('wrong'));
       import.meta.hot.on('vite:afterUpdate', () => log.push('wrong')); {broken}"
    );
    for broken in [&broken, &registers_first] {
      let mut test = HotTest::new(&[
        ("./main.js", "import './a.js'; import './shared.js';"),
        ("./a.js", SOURCE),
        ("./shared.js", ""),
      ])
      .await;
      test.run("count()");
      let update = test.save(&[("./a.js", broken)]).await;
      assert_eq!(update, updated(&[]));
      assert_eq!(
        test.take_log().await,
        format!("{log}error true cb  after"),
        "{broken}"
      );
      let errors = test.take_errors().await;
      assert!(errors.contains(error), "{errors}");
      assert!(errors.contains("Failed to reload file:///a.js"), "{errors}");
      assert_eq!(
        test.0.eval("import('file:///a.js').then((m) => m.v)").await,
        "1"
      );

      // The old module can still be updated. Its disposer runs, again if need
      // be: the state may have changed since.
      test.run("count()");
      let update = test
        .save(&[(
          "./a.js",
          "export const v = 2; log.push('n', import.meta.hot.data.n);",
        )])
        .await;
      assert_eq!(update, updated(&["./a.js"]));
      assert_eq!(test.take_log().await, "dispose n 2 cb 2");
      assert_eq!(test.take_errors().await, "");
    }
  }
}

// The rest of the behaviour.

#[tokio::test]
async fn only_the_disposer_of_the_accepted_module_runs() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './b.js'; import.meta.hot.dispose(() => log.push('main'));
       import.meta.hot.accept('./b.js', () => log.push('cb'));
       import.meta.hot.on('vite:beforeUpdate', async () => {
         await sleep(5); log.push('before'); });",
    ),
    (
      "./b.js",
      "import './c.js'; log.push('b');
       import.meta.hot.dispose(async (data) => {
         log.push('disposing', data === import.meta.hot.data);
         await sleep(20); log.push('disposed'); });",
    ),
    (
      "./c.js",
      "log.push('c'); import.meta.hot.dispose(() => log.push('wrong'));",
    ),
  ])
  .await;
  test.apply(&["./c.js"]).await;
  assert_eq!(
    test.take_log().await,
    "before disposing true disposed c b cb"
  );
}

#[tokio::test]
async fn data_survives_updates() {
  const SOURCE: &str = "const { hot } = import.meta;
    hot.data.runs = (hot.data.runs ?? 0) + 1; log.push(hot.data.runs);
    globalThis.data ??= hot.data; log.push(hot.data === data);
    hot.accept();
    try { hot.data = {}; } catch (e) { log.push(e.name); }";
  let mut test =
    HotTest::new(&[("./main.js", "import './a.js';"), ("./a.js", SOURCE)])
      .await;
  for runs in 2..4 {
    test.apply(&["./a.js"]).await;
    assert_eq!(test.take_log().await, format!("{runs} true TypeError"));
  }
}

/// As in Vite, the last disposer stays if the new copy sets none.
#[tokio::test]
async fn disposer_stays_until_replaced() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; import.meta.hot.accept('./a.js', () => {});",
    ),
    ("./a.js", "import.meta.hot.dispose(() => log.push('d1'));"),
  ])
  .await;
  test.save(&[("./a.js", "")]).await;
  assert_eq!(test.take_log().await, "d1");
  let source = "import.meta.hot.dispose(() => log.push('d3'));";
  test.save(&[("./a.js", source)]).await;
  assert_eq!(test.take_log().await, "d1");
  test.save(&[("./a.js", "")]).await;
  assert_eq!(test.take_log().await, "d3");
}

/// What a module changes in both, and what both import, runs once.
#[tokio::test]
async fn two_files_are_one_update() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './left.js'; import './right.js';
       import.meta.hot.on('vite:beforeUpdate', (e) => log.push('before', e.updates.length));",
    ),
    (
      "./left.js",
      "import { shared } from './shared.js'; log.push('left');
       export { shared }; import.meta.hot.accept((m) => log.push('leftCb', m.shared));",
    ),
    (
      "./right.js",
      "import { shared } from './shared.js'; import './own.js'; log.push('right');
       export { shared }; import.meta.hot.accept((m) => log.push('rightCb', m.shared));",
    ),
    ("./shared.js", "export const shared = 1;"),
    ("./own.js", ""),
  ])
  .await;
  let update = test
    .save(&[
      (
        "./shared.js",
        "log.push('shared'); export const shared = 2;",
      ),
      ("./own.js", "log.push('own');"),
    ])
    .await;
  assert_eq!(
    update,
    updated(&["./left.js", "./own.js", "./right.js", "./shared.js"])
  );
  assert_eq!(
    test.take_log().await,
    "before 2 shared own right left rightCb 2 leftCb 2"
  );
}

/// An error in one of several files keeps all of them from being updated. They
/// are tried again with the next change.
#[tokio::test]
async fn update_is_all_or_nothing() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js'; import './b.js';"),
    (
      "./a.js",
      "import.meta.hot.accept((m) => log.push('a', m?.v));",
    ),
    (
      "./b.js",
      "import.meta.hot.accept((m) => log.push('b', m?.v));",
    ),
  ])
  .await;
  let update = test
    .save(&[
      ("./a.js", "export const v = 2;"),
      ("./b.js", "export const v = 2; throw 1;"),
    ])
    .await;
  assert_eq!(update, updated(&[]));
  assert_eq!(test.take_log().await, "a  b ");
  let update = test.save(&[("./b.js", "export const v = 3;")]).await;
  assert_eq!(update, updated(&["./a.js", "./b.js"]));
  assert_eq!(test.take_log().await, "a 2 b 3");
}

/// The port is held by an older copy of the module, and no edit can free it.
#[tokio::test]
async fn restarts_if_an_address_is_in_use() {
  const ACCEPT: &str = "import.meta.hot.accept();
    import.meta.hot.on('vite:error', () => log.push('error'));";
  let error = "Object.assign(new Error('in use'), { name: 'AddrInUse' })";
  for failing in ["throw", "await null; throw"] {
    let mut test =
      HotTest::new(&[("./main.js", "import './a.js';"), ("./a.js", ACCEPT)])
        .await;
    // Other errors are about the new code, so the old code stays.
    let update = test.save(&[("./a.js", "throw new Error('other');")]).await;
    assert_eq!(update, updated(&[]));
    let update = test
      .save(&[("./a.js", &format!("{failing} {error};"))])
      .await;
    assert_restart(update, "address that is still in use");
    assert_eq!(test.take_log().await, "error error");
  }
}

/// The file with the error isn't loaded, because of the error.
#[tokio::test]
async fn error_is_fixed_in_a_file_that_is_not_loaded() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    ("./a.js", "import.meta.hot.accept((m) => log.push(m?.v));"),
    ("./new.js", "export const v = ;"),
  ])
  .await;
  let update = test.save(&[("./a.js", "export * from './new.js';")]).await;
  assert_eq!(update, updated(&[]));
  let update = test.save(&[("./new.js", "export const v = 2;")]).await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, " 2");
}

#[tokio::test]
async fn restarts_without_an_accepting_module() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; import './b.js';
       import.meta.hot.on('vite:beforeUpdate', () => log.push('wrong'));
       import.meta.hot.on('vite:beforeFullReload', async (e) => {
         await sleep(5); log.push(e.type, e.path); });",
    ),
    (
      "./a.js",
      "import './shared.js'; import.meta.hot.accept(() => log.push('wrong'));",
    ),
    ("./b.js", "import './shared.js';"),
    ("./shared.js", ""),
  ])
  .await;
  // One of the two importers doesn't accept it.
  assert_restart(
    test.apply(&["./shared.js"]).await,
    "no module accepts updates of file:///shared.js",
  );
  assert_restart(test.apply(&["./main.js"]).await, "no module accepts");
  assert_eq!(test.take_log().await, "");
  test.0.runtime.dispatch_hot_full_reload().await.unwrap();
  assert_eq!(test.take_log().await, "full-reload *");
}

#[tokio::test]
async fn files_that_are_not_loaded_are_ignored() {
  let mut test = HotTest::new(&[("./main.js", "import.meta.hot")]).await;
  assert_eq!(test.save(&[("./other.js", "")]).await, updated(&[]));
}

/// Like in Vite, a dependency that isn't imported can't be accepted, but a
/// module that an importer accepts doesn't need to accept itself.
#[tokio::test]
async fn accepted_dependencies_must_be_imported() {
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; import.meta.hot.accept('./b.js', () => log.push('wrong'));",
    ),
    ("./a.js", "import './b.js';"),
    ("./b.js", ""),
  ])
  .await;
  assert_restart(test.apply(&["./b.js"]).await, "no module accepts");
}

#[tokio::test]
async fn accepted_dependencies_follow_redirects() {
  let mut test = ReloadTest::new(&[
    (
      "./main.js",
      "import './alias.js';
       import.meta.hot.accept('./alias.js', (m) => log.push('cb', m.v));",
    ),
    ("./real.js", "export const v = 1;"),
  ]);
  test
    .loader
    .redirects
    .borrow_mut()
    .insert("file:///alias.js".into(), "file:///real.js".into());
  test.run_main().await;
  let mut test = HotTest(test);
  let update = test.save(&[("./real.js", "export const v = 2;")]).await;
  assert_eq!(update, updated(&["./real.js"]));
  assert_eq!(test.take_log().await, "cb 2");
}

#[tokio::test]
async fn accept_exports() {
  // All of its exports are accepted, or it has no importers.
  let mut test = HotTest::new(&[
    ("./main.js", "import { a } from './a.js';"),
    (
      "./a.js",
      "export const a = 1, b = 1;
       import.meta.hot.acceptExports(['a', 'b'], (m) => log.push('cb', m.a));",
    ),
  ])
  .await;
  let update = test
    .save(&[(
      "./a.js",
      "export const a = 2, b = 2; import.meta.hot.acceptExports('a');",
    )])
    .await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, "cb 2");
  // Now `b` isn't accepted, and which names `main.js` uses isn't known.
  assert_restart(test.apply(&["./a.js"]).await, "no module accepts");

  // The importer accepts the update too, and gets the new copy.
  let mut test = HotTest::new(&[
    ("./main.js", "import './user.js';"),
    (
      "./user.js",
      "import { b } from './a.js'; log.push('user', b); import.meta.hot.accept();",
    ),
    (
      "./a.js",
      "export const a = 1, b = 1; import.meta.hot.acceptExports('a', () => log.push('cb'));",
    ),
  ])
  .await;
  let update = test.save(&[("./a.js", "export const a = 2, b = 2;")]).await;
  assert_eq!(update, updated(&["./a.js", "./user.js"]));
  assert_eq!(test.take_log().await, "user 2 cb");
}

/// A module without exports accepts all of them with an empty list.
#[tokio::test]
async fn accept_no_exports() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js'; import './b.js';"),
    (
      "./a.js",
      "import.meta.hot.acceptExports([], () => log.push('cb'));",
    ),
    (
      "./b.js",
      "export const b = 1; import.meta.hot.acceptExports([]);",
    ),
  ])
  .await;
  assert_eq!(test.apply(&["./a.js"]).await, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, "cb");
  assert_restart(test.apply(&["./b.js"]).await, "no module accepts");
}

/// The exports of a module can't be read before it has run.
#[tokio::test]
async fn accept_exports_that_have_no_value_yet() {
  const SOURCE: &str = "import.meta.hot.acceptExports('a');
    await new Promise((resolve) => globalThis.release = resolve);
    export const a = 1;";
  let mut test = HotTest::new(&[
    ("./main.js", "import './other.js';"),
    ("./other.js", "import.meta.hot.accept();"),
    ("./slow.js", SOURCE),
    (
      "./throws.js",
      "import.meta.hot.acceptExports('a'); throw 1; export const a = 1;",
    ),
  ])
  .await;
  test.run("import('file:///throws.js').catch(() => {})");
  test.poll();
  assert_eq!(test.apply(&["./other.js"]).await, updated(&["./other.js"]));

  test.run("import('file:///slow.js')");
  test.poll();
  let update = test.apply(&["./slow.js"]).await;
  assert!(matches!(update, HotUpdate::Retry { .. }), "{update:?}");
}

/// `import("./b.js")` counts as an import of `./b.js`, unless a copy that was
/// replaced does it.
#[tokio::test]
async fn dynamic_importers() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "globalThis.oldLoad = () => import('./b.js');
       await import('./b.js').then((m) => log.push('a', m.v));
       import.meta.hot.accept(() => log.push('cb'));",
    ),
    ("./b.js", "export const v = 1;"),
  ])
  .await;
  assert_eq!(test.0.importers("./b.js"), ["file:///a.js"]);
  let update = test.save(&[("./b.js", "export const v = 2;")]).await;
  assert_eq!(update, updated(&["./a.js", "./b.js"]));
  assert_eq!(test.take_log().await, "a 2 cb");

  test.save(&[("./a.js", "import.meta.hot.accept();")]).await;
  assert!(test.0.importers("./b.js").is_empty());
  assert_eq!(test.0.eval("oldLoad().then((m) => m.v)").await, "2");
  assert!(test.0.importers("./b.js").is_empty());

  // An `import()` that is accepted.
  test
    .save(&[(
      "./a.js",
      "await import('./b.js'); import.meta.hot.accept('./b.js', (m) => log.push('dep', m.v));",
    )])
    .await;
  test.take_log().await;
  let update = test.save(&[("./b.js", "export const v = 3;")]).await;
  assert_eq!(update, updated(&["./b.js"]));
  assert_eq!(test.take_log().await, "dep 3");
}

#[tokio::test]
async fn circular_imports() {
  // a <-> b, where a accepts itself.
  let sources = [
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "import { b } from './b.js'; export const a = 'a'; log.push('a', b);
       import.meta.hot.accept(() => log.push('cb'));",
    ),
    (
      "./b.js",
      "import { a } from './a.js'; export const b = 1; export const f = () => a;",
    ),
  ];
  let mut test = HotTest::new(&sources).await;
  let update = test
    .save(&[(
      "./b.js",
      "import { a } from './a.js'; export const b = 2; export const f = () => a;",
    )])
    .await;
  assert_eq!(update, updated(&["./a.js", "./b.js"]));
  assert_eq!(test.take_log().await, "a 2 cb");

  // New code that doesn't load isn't due to the order.
  assert_eq!(test.save(&[("./b.js", "1 1")]).await, updated(&[]));
  test.take_log().await;
  // It may be when it throws. The browser reloads the page then.
  let update = test
    .save(&[("./b.js", "import { a } from './a.js'; export const b = a;")])
    .await;
  assert_restart(update, "import each other");
  assert!(
    test.take_errors().await.contains("before initialization"),
    "reported"
  );

  // Nothing accepts it.
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    ("./a.js", "import './b.js';"),
    ("./b.js", "import './a.js';"),
  ])
  .await;
  assert_restart(test.apply(&["./b.js"]).await, "no module accepts");

  // The main module is part of the cycle, so there is no module without
  // importers. Vite ignores the change.
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; import './c.js'; import './d.js';",
    ),
    ("./a.js", "import './main.js';"),
    ("./c.js", ""),
    ("./d.js", "import './c.js'; import.meta.hot.accept();"),
  ])
  .await;
  assert_eq!(test.apply(&["./d.js"]).await, updated(&["./d.js"]));
  for changed in ["./a.js", "./main.js", "./c.js"] {
    assert_restart(test.apply(&[changed]).await, "no module accepts");
  }
}

#[tokio::test]
async fn invalidate_without_accepting_importer() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "import.meta.hot.accept(() => import.meta.hot.invalidate('state changed'));",
    ),
  ])
  .await;
  let update = test.save(&[("./a.js", "import.meta.hot.accept();")]).await;
  assert_restart(
    update,
    "file:///a.js was invalidated: state changed (no importer accepts",
  );
}

/// Vite's conditions: only a module that accepts itself, that was updated, and
/// once per update.
#[tokio::test]
async fn invalidate_is_ignored() {
  const SOURCE: &str = "import.meta.hot.accept(); log.push('a');
    globalThis.invalidate = () => import.meta.hot.invalidate();";
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './b.js'; import './c.js';
       import.meta.hot.accept('./c.js', () => import.meta.hot.invalidate());",
    ),
    (
      "./b.js",
      "import './a.js'; import.meta.hot.accept(); log.push('b');",
    ),
    ("./a.js", SOURCE),
    ("./c.js", ""),
  ])
  .await;
  test.run("invalidate()");
  assert_eq!(test.apply(&[]).await, updated(&[]));
  assert_eq!(test.apply(&["./c.js"]).await, updated(&["./c.js"]));
  assert_eq!(test.take_log().await, "");

  test.save(&[("./a.js", SOURCE)]).await;
  assert_eq!(test.take_log().await, "a");
  let mut invalidated = Box::pin(test.0.runtime.hot_invalidated());
  assert!((&mut invalidated).now_or_never().is_none());
  test.run("invalidate(); invalidate()");
  assert!(invalidated.now_or_never().is_some());
  assert_eq!(test.apply(&[]).await, updated(&["./b.js"]));
  assert_eq!(test.take_log().await, "b");
  assert!(test.0.runtime.hot_invalidated().now_or_never().is_none());
}

/// Modules that all invalidate themselves and import each other.
#[tokio::test]
async fn invalidate_ends() {
  const INVALIDATE: &str = "import.meta.hot.accept(() => { log.push('i'); import.meta.hot.invalidate(); });";
  // In a cycle, and in a cycle that the first one isn't part of, which goes on
  // forever in Vite.
  for changed in ["./b.js", "./leaf.js"] {
    let b = format!("import './c.js'; import './leaf.js'; {INVALIDATE}");
    let c = format!("import './b.js'; {INVALIDATE}");
    let mut test = HotTest::new(&[
      ("./main.js", "import './b.js'; import.meta.hot.accept();"),
      ("./b.js", &b),
      ("./c.js", &c),
      ("./leaf.js", INVALIDATE),
    ])
    .await;
    assert_restart(test.apply(&[changed]).await, "circular import");
  }

  // When run, too.
  const RUN: &str = "import.meta.hot.accept(); import.meta.hot.invalidate();";
  let b = format!("import './c.js'; {RUN}");
  let c = format!("import './b.js'; {RUN}");
  let mut test = HotTest::new(&[
    ("./main.js", "import './b.js'; import.meta.hot.accept();"),
    ("./b.js", &b),
    ("./c.js", &c),
  ])
  .await;
  assert_restart(test.apply(&["./b.js"]).await, "circular import");
}

#[tokio::test]
async fn unused_modules_are_pruned() {
  const EFFECT: &str = "import './deep.js'; const { hot } = import.meta;
    hot.data.n = (hot.data.n ?? 0) + 1; log.push('effect', hot.data.n);
    hot.dispose((data) => log.push('dispose', data.n));
    hot.prune(async (data) => { log.push('prune', data.n); });";
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; import './kept.js';
       import.meta.hot.on('vite:beforePrune', (e) => log.push(e.type, e.paths.join()));",
    ),
    (
      "./a.js",
      "import './effect.js'; import './kept.js'; import './plain.js'; import.meta.hot.accept();",
    ),
    ("./effect.js", EFFECT),
    ("./kept.js", "import.meta.hot.prune(() => log.push('wrong'));"),
    ("./plain.js", "log.push('plain');"),
    ("./deep.js", "import.meta.hot.prune(() => log.push('wrong'));"),
  ])
  .await;
  let update = test.save(&[("./a.js", "import.meta.hot.accept();")]).await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(
    test.take_log().await,
    "prune file:///effect.js dispose 1 prune 1"
  );

  // Imported again, it runs again with new data. A module that had nothing to
  // clean up is still there.
  test
    .save(&[(
      "./a.js",
      "import './effect.js'; import './plain.js'; import.meta.hot.accept();",
    )])
    .await;
  assert_eq!(test.take_log().await, "effect 1");

  // Changed together with its importer, which drops it.
  let update = test
    .save(&[("./a.js", "import.meta.hot.accept();"), ("./effect.js", "")])
    .await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(
    test.take_log().await,
    "prune file:///effect.js dispose 1 prune 1"
  );
  assert_eq!(test.take_errors().await, "");
}

/// Nothing of the program runs until the update can go ahead.
#[tokio::test]
async fn refused_update_can_be_retried() {
  const A: &str = "import.meta.hot.accept(() => log.push('cb'));
    import.meta.hot.dispose(() => log.push('dispose'));
    import.meta.hot.on('vite:beforeUpdate', () => log.push('before'));";
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    ("./a.js", A),
    (
      "./slow.js",
      "import.meta.hot.accept(() => log.push('slowCb'));
       import.meta.hot.dispose(() => log.push('dispose'));
       await new Promise((resolve) => globalThis.release = resolve);",
    ),
  ])
  .await;
  test.run("import('file:///slow.js')");
  test.poll();
  let update = test.apply(&["./a.js", "./slow.js"]).await;
  let HotUpdate::Retry { reason } = update else {
    panic!("{update:?}");
  };
  assert!(reason.contains("still being evaluated"), "{reason}");
  test.run("release()");
  test.poll();
  // The new copy waits too.
  test.0.edit("./slow.js", "");
  assert_eq!(test.take_log().await, "");
  // The files are remembered.
  assert_eq!(test.apply(&[]).await, updated(&["./a.js", "./slow.js"]));
  assert_eq!(test.take_log().await, "before dispose dispose cb slowCb");

  test.run("import('file:///never.js')");
  test.poll();
  let update = test.apply(&["./a.js"]).await;
  assert!(matches!(update, HotUpdate::Retry { .. }), "{update:?}");
}

/// An error in one callback doesn't affect anything else, whenever it happens.
#[tokio::test]
async fn errors_in_callbacks_are_reported() {
  const CLEANUP: &str = "import.meta.hot.dispose(async () => { await null; throw new Error('dispose'); });
    import.meta.hot.prune(() => { throw new Error('prune'); });";
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './a.js'; const { hot } = import.meta;
       for (const event of ['beforeUpdate', 'afterUpdate', 'beforePrune', 'invalidate', 'error', 'beforeFullReload']) {
         hot.on('vite:' + event, () => { throw new Error(event); });
         hot.on('vite:' + event, async () => { await null; throw new Error(event + 'Async'); });
         hot.on('vite:' + event, () => log.push(event));
       }",
    ),
    (
      "./a.js",
      "import './effect.js'; const { hot } = import.meta;
       hot.accept(() => { throw new Error('accept'); });
       hot.accept(async () => { await null; throw new Error('acceptAsync'); });
       hot.accept(() => log.push('accept'));
       hot.dispose(() => { throw new Error('disposeA'); });",
    ),
    ("./effect.js", CLEANUP),
  ])
  .await;
  let update = test
    .save(&[(
      "./a.js",
      "log.push('a'); import.meta.hot.accept((m) => log.push('m' + m));
       globalThis.invalidate = () => import.meta.hot.invalidate();",
    )])
    .await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(
    test.take_log().await,
    "beforeUpdate a accept afterUpdate beforePrune"
  );
  assert_eq!(
    test.take_errors().await,
    "beforeUpdate; beforeUpdateAsync; disposeA; accept; afterUpdate; acceptAsync; afterUpdateAsync; beforePrune; beforePruneAsync; dispose; prune"
  );

  test.save(&[("./a.js", "1 1")]).await;
  assert_eq!(
    test.take_log().await,
    "beforeUpdate error mundefined afterUpdate"
  );
  let errors = test.take_errors().await;
  assert!(
    errors.ends_with("; error; afterUpdate; errorAsync; afterUpdateAsync"),
    "{errors}"
  );

  test.run("invalidate()");
  assert_restart(test.apply(&[]).await, "was invalidated");
  test.0.runtime.dispatch_hot_full_reload().await.unwrap();
  assert_eq!(
    test.take_errors().await,
    "invalidate; beforeFullReload; invalidateAsync; beforeFullReloadAsync"
  );
  assert_eq!(test.take_log().await, "invalidate beforeFullReload");
}

/// Like `Ende.exit()` under a file watcher.
#[tokio::test]
async fn termination_is_not_a_failed_update() {
  fn terminate(
    scope: &mut v8::PinScope,
    _args: v8::FunctionCallbackArguments,
    _rv: v8::ReturnValue,
  ) {
    scope.terminate_execution();
  }
  for source in [
    "terminate();",
    "terminate(); throw new Error('unreachable');",
  ] {
    let mut test = HotTest::new(&[
      ("./main.js", "import './a.js';"),
      ("./a.js", "import.meta.hot.accept();"),
    ])
    .await;
    {
      crate::scope!(scope, &mut test.0.runtime);
      let name = v8::String::new(scope, "terminate").unwrap();
      let function = v8::Function::new(scope, terminate).unwrap();
      let global = scope.get_current_context().global(scope);
      global.set(scope, name.into(), function.into());
    }
    test.0.edit("./a.js", source);
    let result = test.0.runtime.apply_hot_update(&[file_url("./a.js")]).await;
    test.0.runtime.v8_isolate().cancel_terminate_execution();
    assert!(result.is_err(), "{source}: {result:?}");
    test.run("if (errors.length > 0) throw errors[0];");
  }
}

/// A disposer that never finishes, when nothing else is going on.
#[tokio::test]
async fn callback_that_never_settles() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "import.meta.hot.dispose(() => new Promise(() => {}));
       import.meta.hot.accept(() => log.push('cb'));",
    ),
  ])
  .await;
  let update = test.save(&[("./a.js", "log.push('a');")]).await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, "a cb");
  assert!(test.take_errors().await.contains("never settles"));

  // The same goes for listeners, of which the disposer and the accept
  // callbacks don't depend either.
  const LISTENING: &str = "import.meta.hot.dispose(() => log.push('dispose'));
    import.meta.hot.accept((m) => log.push(m ? 'cb' : 'failed'));
    for (const event of ['vite:beforeUpdate', 'vite:error']) {
      import.meta.hot.on(event, () => new Promise(() => {}));
    }";
  let mut test =
    HotTest::new(&[("./main.js", "import './a.js';"), ("./a.js", LISTENING)])
      .await;
  let update = test.save(&[("./a.js", "syntax error")]).await;
  assert_eq!(update, updated(&[]));
  assert_eq!(test.take_log().await, "failed");
  let update = test.save(&[("./a.js", "log.push('a');")]).await;
  assert_eq!(update, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, "dispose a cb");
}

/// Dropping the future is like a failed update.
#[tokio::test]
async fn cancelled_update() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "export const v = 1; import.meta.hot.accept((m) => log.push('cb', m.v));",
    ),
  ])
  .await;
  test.0.edit(
    "./a.js",
    "import.meta.hot.accept(() => log.push('wrong')); import './never.js';",
  );
  let a = [file_url("./a.js")];
  assert!(
    Box::pin(test.0.runtime.apply_hot_update(&a))
      .now_or_never()
      .is_none()
  );
  assert_eq!(
    test.0.eval("import('file:///a.js').then((m) => m.v)").await,
    "1"
  );
  test.0.edit("./a.js", "export const v = 2;");
  assert_eq!(test.apply(&[]).await, updated(&["./a.js"]));
  assert_eq!(test.take_log().await, "cb 2");
}

/// Code of a replaced copy can't affect the copy in use, except with
/// `invalidate()`, which accept callbacks call.
#[tokio::test]
async fn replaced_copies_register_nothing() {
  let mut test = HotTest::new(&[
    ("./main.js", "import './a.js';"),
    (
      "./a.js",
      "import.meta.hot.accept(); globalThis.old = () => import.meta.hot;",
    ),
  ])
  .await;
  test
    .save(&[("./a.js", "import.meta.hot.accept(() => log.push('cb'));")])
    .await;
  test.run(
    "old().accept(() => log.push('wrong')); old().dispose(() => log.push('wrong'));
     old().on('vite:beforeUpdate', () => log.push('wrong'));",
  );
  test.apply(&["./a.js"]).await;
  assert_eq!(test.take_log().await, "cb");
}

#[tokio::test]
async fn invalid_usage() {
  let mut test = ReloadTest::new(&[(
    "./main.js",
    "try { import.meta.hot.accept(1); } catch (e) { log.push(e.message); }
     try { import.meta.hot.accept('bare', () => {}); } catch (e) { log.push(e.message); }",
  )]);
  test.run_main().await;
  let log = test.take_log().await;
  assert!(
    log.starts_with("Invalid import.meta.hot.accept() usage"),
    "{log}"
  );
  assert!(log.contains("\"bare\" not prefixed"), "{log}");
}

#[tokio::test]
async fn hot_is_only_there_when_it_can_work() {
  const PROBE: &str = "log.push('hot' in import.meta, typeof import.meta.hot);";
  let sources = [
    ("./main.js", PROBE),
    ("https://example.com/remote.js", PROBE),
    ("data:text/javascript,log.push('hot'in%20import.meta)", ""),
  ];
  let mut test = ReloadTest::with_options(&sources, true);
  test.run_main().await;
  assert_eq!(test.take_log().await, "true object");
  test
    .eval("import('https://example.com/remote.js').then(() => {})")
    .await;
  assert_eq!(test.take_log().await, "false undefined");

  let mut test = ReloadTest::with_options(&sources, false);
  test.run_main().await;
  assert_eq!(test.take_log().await, "false undefined");
  let update = test
    .runtime
    .apply_hot_update(&[file_url("./main.js")])
    .await
    .unwrap();
  assert_restart(update, "not enabled");
  // There are no ops for this that the program could find.
  assert_eq!(
    test
      .eval("Object.keys(Ende.core.ops).filter((n) => /hot|hmr|reload/.test(n)).length")
      .await,
    "0"
  );
}

/// The examples of Vite's docs/guide/api-hmr.md, as written.
#[tokio::test]
async fn vite_documentation_examples() {
  // hot.accept(cb)
  const COUNT: &str = "
export const count = 1

if (import.meta.hot) {
  import.meta.hot.accept((newModule) => {
    if (newModule) {
      // newModule is undefined when SyntaxError happened
      console.log('updated: count is now ', newModule.count)
    }
  })
}
";
  // hot.accept(deps, cb)
  const FOO_USER: &str = "
import { foo } from './foo.js'
import './bar.js'

foo()

if (import.meta.hot) {
  import.meta.hot.accept('./foo.js', (newFoo) => {
    // the callback receives the updated './foo.js' module
    newFoo?.foo()
  })

  // Can also accept an array of dep modules:
  import.meta.hot.accept(
    ['./foo.js', './bar.js'],
    ([newFooModule, newBarModule]) => {
      // The callback receives an array where only the updated module is
      // non null. If the update was not successful (syntax error for ex.),
      // the array is empty
      log.push(typeof newFooModule, typeof newBarModule)
    },
  )
}
";
  // hot.dispose(cb), hot.prune(cb) and hot.data
  const EFFECT: &str = "
function setupSideEffect() { log.push('setup') }

setupSideEffect()

if (import.meta.hot) {
  import.meta.hot.dispose((data) => {
    // cleanup side effect
    log.push('dispose', data.someValue)
  })
}

if (import.meta.hot) {
  import.meta.hot.prune((data) => {
    // cleanup side effect
    log.push('prune', data.someValue)
  })
}

// ok
import.meta.hot.data.someValue = 'hello'
";
  // hot.invalidate(message?: string)
  const INVALIDATE: &str = "
const cannotHandleUpdate = (module) => module.tooDifferent
import.meta.hot.accept((module) => {
  // You may use the new module instance to decide whether to invalidate.
  if (cannotHandleUpdate(module)) {
    import.meta.hot.invalidate()
  }
})
";
  let mut test = HotTest::new(&[
    (
      "./main.js",
      "import './count.js'; import './user.js'; import './holder.js'; import './invalidate.js';
       console.log = (...args) => log.push(...args);",
    ),
    ("./count.js", COUNT),
    ("./user.js", FOO_USER),
    ("./foo.js", "export const foo = () => log.push('foo1');"),
    ("./bar.js", ""),
    (
      "./holder.js",
      "import './effect.js'; import.meta.hot.accept('./effect.js', () => {}); import.meta.hot.accept();",
    ),
    ("./effect.js", EFFECT),
    ("./invalidate.js", INVALIDATE),
  ])
  .await;

  test
    .save(&[("./count.js", &COUNT.replace("count = 1", "count = 2"))])
    .await;
  assert_eq!(test.take_log().await, "updated: count is now  2");
  test.save(&[("./count.js", "1 1")]).await;
  assert_eq!(test.take_log().await, "");
  test.save(&[("./count.js", COUNT)]).await;
  test.take_log().await;

  test
    .save(&[("./foo.js", "export const foo = () => log.push('foo2');")])
    .await;
  assert_eq!(test.take_log().await, "foo2 object undefined");
  test.apply(&["./bar.js"]).await;
  assert_eq!(test.take_log().await, "undefined object");

  test.apply(&["./effect.js"]).await;
  assert_eq!(test.take_log().await, "dispose hello setup");
  test
    .save(&[("./holder.js", "import.meta.hot.accept();")])
    .await;
  assert_eq!(test.take_log().await, "dispose hello prune hello");

  assert_eq!(
    test.apply(&["./invalidate.js"]).await,
    updated(&["./invalidate.js"])
  );
  let source = format!("{INVALIDATE} export const tooDifferent = true;");
  let update = test.save(&[("./invalidate.js", &source)]).await;
  assert_restart(update, "was invalidated");
}
