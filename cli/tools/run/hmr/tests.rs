// Copyright 2026 the Ende authors. MIT license.

//! These run real programs, but take the place of the file watcher: `App::save`
//! reports the changes. See tests/integration/watcher_tests.rs for the rest.

use std::cell::RefCell;
use std::ffi::OsString;
use std::time::Instant;

use ende_core::serde_json;
use ende_core::url::Url;
use ende_runtime::WorkerExecutionMode;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use super::*;
use crate::args::flags_from_vec_with_initial_cwd;
use crate::factory::CliFactory;
use crate::util::file_watcher::WatcherCommunicatorOptions;

/// Makes the program's messages available to `App::wait_for`.
const PRELUDE: &str = r#"
globalThis.log = (...args) =>
  Ende.writeTextFileSync(LOG, args.join(" ") + "\n", { append: true });
console.error = (...args) => log("console.error:", ...args);
addEventListener("load", () => setTimeout(() => log("ready")));
addEventListener("hmr", (e) => log("hmr", e.detail.path.split("/").pop()));
"#;

struct App {
  _temp_dir: tempfile::TempDir,
  dir: PathBuf,
  watcher: Arc<WatcherCommunicator>,
  restart_rx: RefCell<mpsc::UnboundedReceiver<()>>,
  watched_rx: RefCell<mpsc::UnboundedReceiver<Vec<PathBuf>>>,
  watched: RefCell<BTreeSet<PathBuf>>,
  /// How much of the log `wait_for` has gone through.
  position: RefCell<usize>,
}

impl App {
  fn new(files: &[(&str, &str)]) -> Self {
    let temp_dir = tempfile::tempdir().unwrap();
    let dir = canonicalize_path(temp_dir.path()).unwrap().join("app");
    std::fs::create_dir(&dir).unwrap();
    let (paths_to_watch_tx, watched_rx) = mpsc::unbounded_channel();
    let (restart_tx, restart_rx) = mpsc::unbounded_channel();
    let (changed_paths_tx, changed_paths_rx) = broadcast::channel(4);
    let app = Self {
      _temp_dir: temp_dir,
      watcher: Arc::new(WatcherCommunicator::new(WatcherCommunicatorOptions {
        paths_to_watch_tx,
        changed_paths_rx,
        changed_paths_tx,
        restart_tx,
        restart_mode: WatcherRestartMode::Automatic,
        banner: "HMR".to_string(),
      })),
      dir,
      restart_rx: RefCell::new(restart_rx),
      watched_rx: RefCell::new(watched_rx),
      watched: Default::default(),
      position: Default::default(),
    };
    let log = serde_json::Value::from(app.log_path().to_str().unwrap());
    app.write("../prelude.js", &PRELUDE.replace("LOG", &log.to_string()));
    std::fs::write(app.log_path(), "").unwrap();
    app.write("ende.json", "{}");
    for (name, text) in files {
      app.write(name, text);
    }
    app
  }

  fn log_path(&self) -> PathBuf {
    self.dir.join("../log.txt")
  }

  fn write(&self, name: &str, text: &str) {
    std::fs::write(self.dir.join(name), text).unwrap();
  }

  fn report(&self, names: &[&str]) {
    let paths = names
      .iter()
      .filter_map(|name| canonicalize_path(&self.dir.join(name)).ok())
      .collect();
    self.watcher.send(Some(paths)).unwrap();
  }

  fn save(&self, files: &[(&str, &str)]) {
    for (name, text) in files {
      self.write(name, text);
    }
    self.report(&files.iter().map(|(name, _)| *name).collect::<Vec<_>>());
  }

  /// Waits for the next line that contains `text`. Returns the lines up to it.
  async fn wait_for(&self, text: &str) -> String {
    let start = Instant::now();
    loop {
      let log = std::fs::read_to_string(self.log_path()).unwrap();
      let position = *self.position.borrow();
      let mut end = position;
      for line in log[position..].split_inclusive('\n') {
        end += line.len();
        if line.contains(text) {
          *self.position.borrow_mut() = end;
          return log[position..end].to_string();
        }
      }
      if start.elapsed() > Duration::from_secs(30) {
        panic!("no {text:?} in the log since {position}:\n{log}");
      }
      assert!(
        self.restart_rx.borrow_mut().try_recv().is_err(),
        "restarted instead of logging {text:?}:\n{log}"
      );
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
  }

  async fn wait_for_restart(&self) {
    let restart =
      std::future::poll_fn(|cx| self.restart_rx.borrow_mut().poll_recv(cx));
    if tokio::time::timeout(Duration::from_secs(30), restart)
      .await
      .is_err()
    {
      let log = std::fs::read_to_string(self.log_path()).unwrap();
      panic!("no restart:\n{log}");
    }
  }

  fn is_watched(&self, name: &str) -> bool {
    let mut watched = self.watched.borrow_mut();
    while let Ok(paths) = self.watched_rx.borrow_mut().try_recv() {
      watched.extend(paths);
    }
    watched.contains(&self.dir.join(name))
  }

  /// Runs `main` with some of the arguments of `ende run`, until it is done.
  async fn run(
    &self,
    main: &str,
    args: &[&str],
    mode: WorkerExecutionMode,
  ) -> Result<i32, CoreError> {
    let mut argv: Vec<OsString> =
      vec!["ende".into(), "run".into(), "--watch-hmr".into()];
    argv.extend(args.iter().map(OsString::from));
    argv.push("--no-prompt".into());
    argv.push(format!("--allow-write={}", self.log_path().display()).into());
    argv.push("--preload=../prelude.js".into());
    argv.push(main.into());
    let mut flags =
      flags_from_vec_with_initial_cwd(argv, Some(self.dir.clone())).unwrap();
    flags.internal.cache_path = Some(self.dir.join("../ende_dir"));
    flags.initial_cwd = Some(self.dir.clone());
    let factory =
      CliFactory::from_flags_for_watcher(Arc::new(flags), self.watcher.clone());
    let options = factory.cli_options().unwrap();
    let mut worker = factory
      .create_cli_main_worker_factory()
      .await
      .unwrap()
      .create_main_worker(
        mode,
        options.resolve_main_module().unwrap().clone(),
        options.preload_modules().unwrap(),
      )
      .unwrap();
    worker.run().await
  }

  /// Runs `main` while `test` runs, which has to end first.
  async fn test(&self, main: &str, args: &[&str], test: impl Future) {
    select! {
      biased;
      _ = test => {}
      result = self.run(main, args, WorkerExecutionMode::Run) => {
        let log = std::fs::read_to_string(self.log_path()).unwrap();
        panic!("the program ended with {result:?}:\n{log}");
      }
    }
  }
}

/// A module that accepts its own updates.
fn accepted(version: &str) -> String {
  format!(
    r#"
      const hot = import.meta.hot;
      log("run {version}", "after", hot.data.version ?? "nothing");
      hot.accept();
      hot.dispose((data) => data.version = "{version}");
    "#
  )
}

/// Keeps the program running.
const KEEP_ALIVE: &str = "setInterval(() => {}, 1000);";

async fn get(port: u16) -> String {
  let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
    .await
    .unwrap();
  stream
    .write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
    .await
    .unwrap();
  let mut response = String::new();
  stream.read_to_string(&mut response).await.unwrap();
  response
}

#[tokio::test]
async fn replaces_the_handler_of_a_running_server() {
  let handler = |text: &str| {
    format!(
      r#"
        const requests: number[] = import.meta.hot!.data.requests ??= [];
        export function handler(): Response {{
          requests.push(1);
          return new Response("{text} " + requests.length);
        }}
      "#
    )
  };
  let app = App::new(&[
    ("handler.ts", &handler("old")),
    (
      "main.ts",
      r#"
        import { handler } from "./handler.ts";
        let current = handler;
        const server = Ende.serve(
          { port: 0, onListen: () => {} },
          () => current(),
        );
        log("port", server.addr.port);
        import.meta.hot!.accept("./handler.ts", (m) => current = m!.handler);
      "#,
    ),
  ]);
  let test = async {
    let log = app.wait_for("port").await;
    let port = log.trim().rsplit_once(' ').unwrap().1.parse().unwrap();
    app.wait_for("ready").await;
    assert!(get(port).await.contains("old 1"));
    app.save(&[("handler.ts", &handler("new"))]);
    app.wait_for("hmr handler.ts").await;
    assert!(get(port).await.contains("new 2"));
    app.save(&[("handler.ts", &handler("newer"))]);
    app.wait_for("hmr handler.ts").await;
    assert!(get(port).await.contains("newer 3"));
  };
  app.test("main.ts", &["--allow-net"], test).await;
}

#[tokio::test]
async fn hands_over_data() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
  ]);
  let test = async {
    app.wait_for("run 1 after nothing").await;
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2"))]);
    app.wait_for("run 2 after 1").await;
    app.wait_for("hmr a.js").await;
    app.save(&[("a.js", &accepted("3"))]);
    app.wait_for("run 3 after 2").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn restarts_if_nothing_accepts_the_update() {
  let app = App::new(&[
    (
      "main.js",
      &format!(
        r#"
          import "./a.js";
          import.meta.hot.on("vite:beforeFullReload", () => log("goodbye"));
          {KEEP_ALIVE}
        "#
      ),
    ),
    ("a.js", ""),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", "log('new code')")]);
    app.wait_for_restart().await;
    assert_eq!(app.wait_for("goodbye").await, "goodbye\n");
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn a_restart_does_not_wait_for_the_program() {
  let app = App::new(&[(
    "main.js",
    &format!(
      r#"
        import.meta.hot.on(
          "vite:beforeFullReload",
          () => new Promise(() => {{}}),
        );
        {KEEP_ALIVE}
      "#
    ),
  )]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("main.js", "")]);
    app.wait_for_restart().await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn loads_new_imports() {
  let app = App::new(&[
    ("main.js", &format!("import './a.ts'; {KEEP_ALIVE}")),
    ("a.ts", &accepted("1")),
    ("b.ts", "export const b: string = 'b1';"),
  ]);
  let test = async {
    app.wait_for("ready").await;
    assert!(app.is_watched("a.ts"));
    assert!(!app.is_watched("b.ts"));
    let with_import = format!(
      "import {{ b }} from './b.ts'; log('imported', b); {}",
      accepted("2")
    );
    app.save(&[("a.ts", &with_import)]);
    app.wait_for("imported b1").await;
    app.wait_for("hmr a.ts").await;
    assert!(app.is_watched("b.ts"));
    app.save(&[("b.ts", "export const b: string = 'b2';")]);
    app.wait_for("imported b2").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn keeps_running_after_a_syntax_error() {
  let app = App::new(&[
    ("main.js", &format!("import './a.ts'; {KEEP_ALIVE}")),
    ("a.ts", &accepted("1")),
    ("b.ts", ""),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.ts", "fnction foo() {}")]);
    let log = app.wait_for("console.error: Failed to reload").await;
    assert!(log.contains("a.ts"), "{log}");
    app.save(&[("a.ts", "fnction bar() {}")]);
    app.wait_for("console.error: Failed to reload").await;
    app.save(&[("a.ts", &accepted("2"))]);
    let log = app.wait_for("run 2 after 1").await;
    assert!(!log.contains("hmr a.ts"), "{log}");
    app.wait_for("hmr a.ts").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn keeps_running_after_an_error_while_running_new_code() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", "throw new Error('oh no');")]);
    let log = app.wait_for("console.error: Failed to reload").await;
    assert!(log.contains("oh no"), "{log}");
    app.save(&[("a.js", &accepted("2"))]);
    app.wait_for("run 2 after 1").await;
  };
  app.test("main.js", &[], test).await;
}

/// The failed copy keeps the port, so it can't be fixed without a restart.
#[tokio::test]
async fn restarts_if_failed_code_left_a_server_behind() {
  let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  let port = listener.local_addr().unwrap().port();
  drop(listener);
  let server = format!(
    "const server = Ende.serve(
       {{ port: {port}, hostname: '127.0.0.1', onListen: () => log('listening') }},
       () => new Response(),
     );
     import.meta.hot.accept();
     import.meta.hot.dispose(() => server.shutdown());"
  );
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &server),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &format!("{server} throw new Error('oh no');"))]);
    app.wait_for("listening").await;
    app.wait_for("console.error: Failed to reload").await;
    app.save(&[("a.js", &format!("{server} log('fixed');"))]);
    app.wait_for_restart().await;
  };
  app.test("main.js", &["--allow-net"], test).await;
}

#[tokio::test]
async fn applies_a_fix_in_a_file_that_was_never_loaded() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
    ("b.js", "export const b = ;"),
  ]);
  let test = async {
    app.wait_for("ready").await;
    let with_import = format!(
      "import {{ b }} from './b.js'; log('b is', b); {}",
      accepted("2")
    );
    app.save(&[("a.js", &with_import)]);
    app.wait_for("console.error: Failed to reload").await;
    app.save(&[("b.js", "export const b = 'fixed';")]);
    app.wait_for("b is fixed").await;
    app.wait_for("run 2 after 1").await;
    app.wait_for("hmr a.js").await;
  };
  app.test("main.js", &[], test).await;
}

/// `main.js` that reports where `fail()` of `a.ts` throws.
const TRACE_MAIN: &str = r#"
  import { fail } from "./a.ts";
  let current = fail;
  import.meta.hot.accept("./a.ts", (m) => { if (m) current = m.fail; });
  const trace = () => {
    try {
      current();
    } catch (error) {
      log("at", error.stack.match(/a\.ts:\d+/)[0]);
    }
  };
  setInterval(trace, 20);
  // The old code isn't back yet. What this looks up must not be remembered.
  import.meta.hot.on("vite:error", trace);
"#;

/// Emitted without the interface, so `fail` moves up.
fn trace_module(lines: usize) -> String {
  format!(
    "interface A {{\n{}}}\nexport function fail(): void {{\n  throw new Error();\n}}\n",
    "  a: string;\n".repeat(lines)
  )
}

#[tokio::test]
async fn stack_traces_have_the_positions_of_the_code_that_runs() {
  let app = App::new(&[("main.js", TRACE_MAIN), ("a.ts", &trace_module(1))]);
  let test = async {
    app.wait_for("ready").await;
    app.wait_for("at a.ts:5").await;
    app.save(&[("a.ts", &trace_module(4))]);
    app.wait_for("hmr a.ts").await;
    app.wait_for("at a.ts:8").await;
    app.save(&[("a.ts", "fnction foo() {}")]);
    app.wait_for("console.error: Failed to reload").await;
    app.wait_for("at a.ts:8").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn files_saved_together_are_one_update() {
  let module = |name: &str, version: u32| {
    format!("export const {name} = '{name}{version}';")
  };
  let app = App::new(&[
    (
      "main.js",
      &format!(
        r#"
          import "./a.js";
          import "./b.js";
          import.meta.hot.accept(["./a.js", "./b.js"], () => {{}});
          import.meta.hot.on("vite:beforeUpdate", (update) => {{
            const paths = update.updates.map((u) => u.acceptedPath);
            log("updating", paths.map((p) => p.split("/").pop()).sort());
          }});
          {KEEP_ALIVE}
        "#
      ),
    ),
    ("a.js", &module("a", 1)),
    ("b.js", &module("b", 1)),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &module("a", 2)), ("b.js", &module("b", 2))]);
    app.wait_for("updating a.js,b.js").await;
    app.wait_for("hmr a.js").await;
    app.wait_for("hmr b.js").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn an_error_in_one_file_holds_back_the_files_saved_with_it() {
  let app = App::new(&[
    (
      "main.js",
      &format!("import './a.js'; import './b.js'; {KEEP_ALIVE}"),
    ),
    ("a.js", &accepted("a1")),
    ("b.js", &accepted("b1")),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", "fnction foo() {}"), ("b.js", &accepted("b2"))]);
    app.wait_for("console.error: Failed to reload").await;
    app.save(&[("a.js", &accepted("a2"))]);
    let log = app.wait_for("hmr a.js").await;
    assert!(log.contains("run a2 after a1"), "{log}");
    assert!(log.contains("run b2 after b1"), "{log}");
  };
  app.test("main.js", &[], test).await;
}

/// Accepts its updates, but passes them on when it runs again.
const INVALIDATED: &str = r#"
  import.meta.hot.accept((m) => import.meta.hot.invalidate("not me"));
"#;

#[tokio::test]
async fn an_invalidated_update_goes_to_the_importers() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &format!("import './b.js'; {}", accepted("a"))),
    ("b.js", INVALIDATED),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.report(&["b.js"]);
    let log = app.wait_for("hmr b.js").await;
    assert!(log.contains("run a after a"), "{log}");
    assert!(log.contains("hmr a.js"), "{log}");
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn an_invalidated_update_that_nothing_accepts_is_a_restart() {
  let app = App::new(&[
    ("main.js", &format!("import './b.js'; {KEEP_ALIVE}")),
    ("b.js", INVALIDATED),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.report(&["b.js"]);
    app.wait_for_restart().await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn an_update_can_be_invalidated_later() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &format!("import './b.js'; {}", accepted("a"))),
    ("b.js", "import.meta.hot.accept();"),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[(
      "b.js",
      r#"
        import.meta.hot.accept();
        if (!import.meta.hot.data.ran) {
          import.meta.hot.data.ran = true;
          setTimeout(() => import.meta.hot.invalidate(), 50);
        }
      "#,
    )]);
    app.wait_for("hmr b.js").await;
    app.wait_for("run a after a").await;
    app.wait_for("hmr a.js").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn restarts_for_files_that_are_not_replaceable_modules() {
  let main = format!(
    r#"
      import "./a.js";
      import "./both.js";
      import text from "./text.js" with {{ type: "text" }};
      import both from "./both.js" with {{ type: "text" }};
      import json from "./data.json" with {{ type: "json" }};
      import.meta.hot.accept(["./a.js", "./both.js"], () => {{}});
      new Worker(import.meta.resolve("./worker.js"), {{ type: "module" }})
        .onmessage = (e) => log("worker", e.data);
      globalThis.load = () => import("./lazy.js");
      {KEEP_ALIVE}
    "#
  );
  let files = [
    ("main.js", main.as_str()),
    ("a.js", ""),
    ("both.js", ""),
    ("text.js", ""),
    ("data.json", "{}"),
    ("lazy.js", ""),
    (
      "worker.js",
      "import './shared.js'; postMessage(typeof import.meta.hot);",
    ),
    ("shared.js", ""),
  ];
  for changed in [
    &["both.js"][..],
    &["text.js"],
    &["data.json"],
    &["lazy.js"],
    &["worker.js"],
    &["shared.js"],
    &["ende.json"],
    // What can be replaced doesn't hide what can't.
    &["a.js", "data.json"],
    // This is how the watcher reports removed files.
    &[],
  ] {
    let app = App::new(&files);
    let test = async {
      let log = app.wait_for("worker").await;
      assert!(log.contains("worker undefined"), "{log}");
      if !log.contains("ready") {
        app.wait_for("ready").await;
      }
      // Without this, a restart wouldn't prove anything.
      app.report(&["a.js"]);
      app.wait_for("hmr a.js").await;
      app.report(changed);
      app.wait_for_restart().await;
    };
    app.test("main.js", &["--allow-read"], test).await;
  }
}

#[tokio::test]
async fn restarts_if_a_file_was_removed_while_another_changed() {
  for removed in ["b.js", "ende.json"] {
    let app = App::new(&[
      (
        "main.js",
        &format!("import './a.js'; import './b.js'; {KEEP_ALIVE}"),
      ),
      ("a.js", &accepted("1")),
      ("b.js", ""),
    ]);
    let test = async {
      app.wait_for("ready").await;
      std::fs::remove_file(app.dir.join(removed)).unwrap();
      app.report(&["a.js"]);
      app.wait_for_restart().await;
    };
    app.test("main.js", &[], test).await;
  }
}

#[cfg(unix)]
#[tokio::test]
async fn finds_modules_behind_symlinks() {
  let app = App::new(&[
    ("main.js", &format!("import './link.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
  ]);
  std::os::unix::fs::symlink(app.dir.join("a.js"), app.dir.join("link.js"))
    .unwrap();
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2"))]);
    app.wait_for("run 2 after 1").await;
    app.wait_for("hmr link.js").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn updates_every_module_of_a_file() {
  let app = App::new(&[
    (
      "main.js",
      &format!(
        "import './a%20b%25.js?1'; import './a%20b%25.js?2'; {KEEP_ALIVE}"
      ),
    ),
    ("a b%.js", &accepted("1")),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a b%.js", &accepted("2"))]);
    let log = app.wait_for("hmr a%20b%25.js?2").await;
    assert_eq!(log.matches("run 2 after 1").count(), 2, "{log}");
    assert!(log.contains("hmr a%20b%25.js?1"), "{log}");
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn new_imports_get_the_checks_of_static_imports() {
  // The project folder can be imported from without read access, but nothing
  // outside it.
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
    ("inside.js", "log('ran inside.js');"),
    ("../outside.js", "log('ran outside.js');"),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", "import '../outside.js';")]);
    let log = app.wait_for("console.error: Failed to reload").await;
    assert!(log.contains("read access"), "{log}");
    app.save(&[("a.js", &format!("import './inside.js'; {}", accepted("2")))]);
    let log = app.wait_for("run 2 after 1").await;
    assert!(log.contains("ran inside.js"), "{log}");
    assert!(!log.contains("ran outside.js"), "{log}");
  };
  app.test("main.js", &[], test).await;
}

/// It is only still loaded because the program ran before, so it isn't clear
/// which checks its imports should get.
#[tokio::test]
async fn restarts_if_a_changed_file_is_not_imported_any_more() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &format!("import './b.js'; {}", accepted("1"))),
    ("b.js", ""),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2")), ("b.js", "import './main.js';")]);
    app.wait_for_restart().await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn new_imports_get_the_checks_of_dynamic_imports() {
  let app = App::new(&[
    (
      "main.js",
      &format!("const name = './a.js'; await import(name); {KEEP_ALIVE}"),
    ),
    ("a.js", &accepted("1")),
    ("b.js", "log('ran b.js');"),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &format!("import './b.js'; {}", accepted("2")))]);
    let log = app.wait_for("console.error: Failed to reload").await;
    assert!(log.contains("Requires read access"), "{log}");
    app.save(&[("a.js", &accepted("3"))]);
    let log = app.wait_for("run 3 after 1").await;
    assert!(!log.contains("ran b.js"), "{log}");
  };
  let allow_read = format!("--allow-read={}", app.dir.join("a.js").display());
  app.test("main.js", &[&allow_read], test).await;
}

/// Serves an empty module to everyone.
async fn serve_module() -> Url {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let port = listener.local_addr().unwrap().port();
  ende_core::unsync::spawn(async move {
    loop {
      let (mut stream, _) = listener.accept().await.unwrap();
      let mut request = [0; 4096];
      let _ = stream.read(&mut request).await;
      let _ = stream
        .write_all(
          b"HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
    }
  });
  Url::parse(&format!("http://127.0.0.1:{port}/remote.js")).unwrap()
}

#[tokio::test]
async fn new_remote_imports_need_permission_and_are_locked() {
  let url = serve_module().await;
  let host = format!("127.0.0.1:{}", url.port().unwrap());
  for (args, is_allowed) in [
    (vec![format!("--allow-import={host}")], true),
    (vec![], false),
  ] {
    let app = App::new(&[
      ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
      ("a.js", &accepted("1")),
    ]);
    let test = async {
      app.wait_for("ready").await;
      app.save(&[("a.js", &format!("import '{url}'; {}", accepted("2")))]);
      if is_allowed {
        app.wait_for("run 2 after 1").await;
        let lockfile =
          std::fs::read_to_string(app.dir.join("ende.lock")).unwrap();
        assert!(lockfile.contains(url.as_str()), "{lockfile}");
      } else {
        let log = app.wait_for("console.error: Failed to reload").await;
        assert!(log.contains("import access"), "{log}");
      }
    };
    let args: Vec<_> = args.iter().map(|arg| arg.as_str()).collect();
    app.test("main.js", &args, test).await;
  }
}

#[tokio::test]
async fn restarts_if_the_lockfile_can_not_change() {
  let url = serve_module().await;
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
    ("ende.lock", r#"{ "version": "5" }"#),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &format!("import '{url}'; {}", accepted("2")))]);
    app.wait_for_restart().await;
  };
  app
    .test("main.js", &["--allow-import", "--frozen-lockfile"], test)
    .await;
}

/// The rules in `isolate`, and what the lockfile says about them, are checked
/// when the program is started, so an update must not get around them.
#[tokio::test]
async fn restarts_if_a_new_import_conflicts_with_the_sandboxes() {
  let config = r#"{
    "isolate": {
      "./sandboxed/": { "permissions": { "write": ["./data"] } }
    }
  }"#;
  let lockfile = r#"{
    "version": "5",
    "isolate": { "./data/": { "grant": {}, "runs": [{ "grant": {} }] } }
  }"#;
  for (name, text) in [("ende.json", config), ("ende.lock", lockfile)] {
    let app = App::new(&[
      ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
      ("a.js", &accepted("1")),
      (name, text),
    ]);
    std::fs::create_dir(app.dir.join("data")).unwrap();
    let test = async {
      app.wait_for("ready").await;
      // The configuration itself is fine.
      app.save(&[("a.js", &accepted("2"))]);
      app.wait_for("hmr a.js").await;
      app.write("data/mod.js", "log('ran mod.js');");
      app.save(&[(
        "a.js",
        &format!("import './data/mod.js'; {}", accepted("3")),
      )]);
      app.wait_for_restart().await;
      let log = std::fs::read_to_string(app.log_path()).unwrap();
      assert!(!log.contains("ran mod.js"), "{log}");
    };
    app.test("main.js", &["--allow-write"], test).await;
  }
}

#[tokio::test]
async fn a_module_imported_again_later_has_the_current_code() {
  let app = App::new(&[
    (
      "main.js",
      &format!(
        r#"
          import "./a.js";
          import.meta.hot.accept("./a.js", (m) => m.next?.());
          {KEEP_ALIVE}
        "#
      ),
    ),
    ("a.js", "import './b.js';"),
    ("b.js", "log('b1');"),
  ]);
  let test = async {
    app.wait_for("ready").await;
    // `b.js` is evicted, but only runs again because of the callback.
    app.save(&[
      (
        "a.js",
        "export const next = () => import('./b.js').then(() => log('next'));",
      ),
      ("b.js", "log('b2');"),
    ]);
    let log = app.wait_for("next").await;
    assert!(log.contains("b2"), "{log}");
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn waits_for_modules_that_are_still_running() {
  let app = App::new(&[
    (
      "main.js",
      &format!(
        r#"
          import("./a.js");
          globalThis.done = Promise.withResolvers();
          import.meta.hot.on("vite:beforeUpdate", () => log("updating"));
          {KEEP_ALIVE}
        "#
      ),
    ),
    (
      "a.js",
      &format!(
        r#"
          {}
          log("waiting");
          await new Promise((resolve) => setTimeout(resolve, 500));
          log("done waiting");
        "#,
        accepted("1")
      ),
    ),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2"))]);
    let log = app.wait_for("run 2 after 1").await;
    assert!(log.contains("done waiting"), "{log}");
  };
  app.test("main.js", &["--allow-read"], test).await;
}

#[tokio::test]
async fn restarts_if_a_module_never_stops_running() {
  let app = App::new(&[
    ("main.js", &format!("import('./a.js'); {KEEP_ALIVE}")),
    (
      "a.js",
      &format!("{} await new Promise(() => {{}});", accepted("1")),
    ),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2"))]);
    app.wait_for_restart().await;
  };
  app.test("main.js", &["--allow-read"], test).await;
}

#[tokio::test]
async fn restarts_if_an_update_hangs_and_files_change_again() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    (
      "a.js",
      r#"
        import.meta.hot.accept();
        import.meta.hot.dispose(() => {
          log("disposing");
          return new Promise(() => {});
        });
      "#,
    ),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2"))]);
    app.wait_for("disposing").await;
    app.save(&[("a.js", &accepted("3"))]);
    app.wait_for_restart().await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn applies_changes_that_arrive_during_an_update() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    (
      "a.js",
      r#"
        import.meta.hot.accept();
        import.meta.hot.dispose(() => {
          log("disposing");
          return new Promise((resolve) => setTimeout(resolve, 300));
        });
      "#,
    ),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[("a.js", &accepted("2"))]);
    app.wait_for("disposing").await;
    app.save(&[("a.js", &accepted("3"))]);
    app.wait_for("run 3").await;
  };
  app.test("main.js", &[], test).await;
}

#[tokio::test]
async fn an_error_in_the_program_ends_it() {
  for code in [
    "setTimeout(() => { throw new Error('oh no'); })",
    "setTimeout(() => { Promise.reject(new Error('oh no')); })",
  ] {
    let app = App::new(&[(
      "main.js",
      &format!("addEventListener('load', () => {{ {code} }}); {KEEP_ALIVE}"),
    )]);
    let result = app.run("main.js", &[], WorkerExecutionMode::Run).await;
    let error = result.unwrap_err().to_string();
    assert!(error.contains("oh no"), "{error}");
    // Now the watcher takes over.
    assert!(app.restart_rx.borrow_mut().try_recv().is_err());
    app.report(&["main.js"]);
    assert!(app.restart_rx.borrow_mut().try_recv().is_ok());
  }
}

#[tokio::test]
async fn an_error_after_an_update_ends_the_program() {
  let app = App::new(&[
    ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
    ("a.js", &accepted("1")),
  ]);
  let test = async {
    app.wait_for("ready").await;
    app.save(&[(
      "a.js",
      "setTimeout(() => { throw new Error('oh no'); }, 10); import.meta.hot.accept();",
    )]);
    std::future::pending::<()>().await;
  };
  let result = select! {
    _ = test => unreachable!(),
    result = app.run("main.js", &[], WorkerExecutionMode::Run) => result,
  };
  let error = result.unwrap_err().to_string();
  assert!(error.contains("oh no"), "{error}");
  assert!(app.restart_rx.borrow_mut().try_recv().is_err());
}

#[tokio::test]
async fn a_program_that_exits_ends() {
  for code in [
    "Ende.exit(42);",
    "await null; Ende.exit(42);",
    "setTimeout(() => Ende.exit(42));",
    "import.meta.hot.accept(); addEventListener('hmr', () => Ende.exit(42));",
  ] {
    let app = App::new(&[
      ("main.js", &format!("import './a.js'; {KEEP_ALIVE}")),
      (
        "a.js",
        "import.meta.hot.accept(() => log('accepted')); log('run 1');",
      ),
    ]);
    let test = async {
      app.wait_for("ready").await;
      app.save(&[("a.js", code)]);
      std::future::pending::<()>().await;
    };
    let result = select! {
      _ = test => unreachable!(),
      result = app.run("main.js", &[], WorkerExecutionMode::Run) => result,
    };
    assert_eq!(result.unwrap(), 42, "{code}");
    // The watcher waits for a change.
    assert!(app.restart_rx.borrow_mut().try_recv().is_err());
    app.report(&["a.js"]);
    assert!(app.restart_rx.borrow_mut().try_recv().is_ok());
  }
}

#[tokio::test]
async fn a_change_as_the_program_finishes_is_not_lost() {
  let app = App::new(&[(
    "main.js",
    "addEventListener('load', () => setTimeout(() => {}, 100));",
  )]);
  let test = async {
    app.wait_for("ready").await;
    // Both are due when the program continues.
    #[allow(clippy::disallowed_methods, reason = "it has to block")]
    std::thread::sleep(Duration::from_millis(150));
    app.report(&["main.js"]);
    std::future::pending::<()>().await;
  };
  let result = select! {
    _ = test => unreachable!(),
    result = app.run("main.js", &[], WorkerExecutionMode::Run) => result,
  };
  assert_eq!(result.unwrap(), 0);
  assert!(app.restart_rx.borrow_mut().try_recv().is_ok());
}

#[tokio::test]
async fn parallel_servers_restart() {
  let app = App::new(&[(
    "main.js",
    &format!("log('hot', import.meta.hot); {KEEP_ALIVE}"),
  )]);
  let test = async {
    app.wait_for("hot").await;
    app.wait_for("ready").await;
    app.report(&["main.js"]);
    app.wait_for_restart().await;
    let log = std::fs::read_to_string(app.log_path()).unwrap();
    assert!(log.contains("hot \n"), "{log}");
  };
  let mode = WorkerExecutionMode::ServeMain { worker_count: 1 };
  select! {
    biased;
    _ = test => {}
    result = app.run("main.js", &[], mode) => panic!("ended: {result:?}"),
  }
}

#[test]
fn finds_the_modules_of_a_path() {
  let temp_dir = tempfile::tempdir().unwrap();
  let dir = canonicalize_path(temp_dir.path()).unwrap();
  let url =
    |name: &str| ModuleSpecifier::from_file_path(dir.join(name)).unwrap();
  for name in ["a.js", "b c.js", "d.js"] {
    std::fs::write(dir.join(name), "").unwrap();
  }
  let mut with_query = url("b c.js");
  with_query.set_query(Some("1"));
  let modules = [
    url("a.js"),
    url("b c.js"),
    with_query.clone(),
    url("missing.js"),
    ModuleSpecifier::parse("https://example.com/a.js").unwrap(),
  ];
  let find = |names: &[&str], used_elsewhere: &[ModuleSpecifier]| {
    let paths = names.iter().map(|name| dir.join(name)).collect();
    modules_at_paths(&paths, &modules, used_elsewhere)
  };
  assert_eq!(find(&["a.js"], &[]), Ok(vec![url("a.js")]));
  assert_eq!(
    find(&["a.js", "b c.js"], &[url("d.js")]),
    Ok(vec![url("a.js"), url("b c.js"), with_query])
  );
  assert_eq!(
    find(&["a.js", "d.js"], &[]),
    Err(format!(
      "{} isn't a loaded module",
      dir.join("d.js").display()
    ))
  );
  assert_eq!(
    find(&["a.js"], &[url("a.js")]),
    Err(format!(
      "{} is used by a worker or as data",
      dir.join("a.js").display()
    ))
  );
}
