// Copyright 2026 the Ende authors. MIT license.

//! Most of these run a real app whose files are "embedded" by [`App::run`], as
//! `ende desktop` does it. [`App::wait_for_restart`] takes the place of the
//! `ende desktop` process.

use std::borrow::Cow;
use std::cell::Cell;
use std::cell::RefCell;
use std::future::Future;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Instant;

use deno_media_type::MediaType;
use ende_lib::standalone::binary::Metadata;
use ende_lib::standalone::binary::SerializedWorkspaceResolver;
use ende_lib::standalone::virtual_fs::AddFileDataOptions;
use ende_lib::standalone::virtual_fs::VfsBuilder;
use ende_lib::standalone::virtual_fs::VirtualDirectory;
use ende_resolver::emit::transpile_for_ende_compile;
use ende_resolver::ende_json::transpile_options_from_ende_json;
use ende_runtime::ende_permissions::PermissionsOptions;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

use super::*;
use crate::binary::StandaloneData;
use crate::binary::StandaloneModules;
use crate::file_system::EndeRtSys;
use crate::file_system::FileBackedVfs;
use crate::file_system::VfsRoot;
use crate::hot::HotModules;
use crate::run::RunOptions;
use crate::run::run_with_options;

const TOKEN: &str = "token";

/// Makes the app's messages available to `App::wait_for`.
const PRELUDE: &str = r#"
globalThis.log = (...args) =>
  Ende.writeTextFileSync(LOG, args.join(" ") + "\n", { append: true });
console.error = (...args) => log("console.error:", ...args);
addEventListener("load", () => setTimeout(() => log("ready")));
addEventListener("hmr", (e) => log("hmr", e.detail.path.split("/").pop()));
"#;

struct App {
  _temp_dir: test_util::TempDir,
  dir: PathBuf,
  /// Files the build doesn't know the code of, as with `--include`.
  included: Vec<&'static str>,
  log_position: Cell<usize>,
  updates: Arc<AtomicUsize>,
  last_saved: RefCell<Vec<String>>,
  parent: TcpListener,
}

impl App {
  async fn new(files: &[(&str, &str)]) -> Self {
    let temp_dir = test_util::TempDir::new();
    let dir = temp_dir.path().canonicalize().join("app").to_path_buf();
    std::fs::create_dir(&dir).unwrap();
    let app = Self {
      _temp_dir: temp_dir,
      dir,
      included: vec![],
      log_position: Default::default(),
      updates: Default::default(),
      last_saved: Default::default(),
      parent: TcpListener::bind("127.0.0.1:0").await.unwrap(),
    };
    let log = serde_json::Value::from(app.log_path().to_str().unwrap());
    app.write("prelude.js", &PRELUDE.replace("LOG", &log.to_string()));
    std::fs::write(app.log_path(), "").unwrap();
    for (name, text) in files {
      app.write(name, text);
    }
    app
  }

  fn log_path(&self) -> PathBuf {
    self.dir.join("../log.txt")
  }

  fn log(&self) -> String {
    std::fs::read_to_string(self.log_path()).unwrap()
  }

  fn write(&self, name: &str, text: &str) {
    let path = self.dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
  }

  fn save(&self, files: &[(&str, &str)]) {
    for (name, text) in files {
      self.write(name, text);
    }
    *self.last_saved.borrow_mut() =
      files.iter().map(|(name, _)| name.to_string()).collect();
  }

  /// File watchers can lose events, or start late. Saving the same content
  /// again must not change anything otherwise.
  fn save_again(&self) {
    for name in &*self.last_saved.borrow() {
      let path = self.dir.join(name);
      let source = std::fs::read(&path).unwrap();
      std::fs::write(path, source).unwrap();
    }
  }

  /// Waits for the next line that contains `text`. Returns the lines up to it.
  async fn wait_for(&self, text: &str) -> String {
    let start = Instant::now();
    let mut attempts = 0;
    loop {
      let log = self.log();
      let position = self.log_position.get();
      let mut end = position;
      for line in log[position..].split_inclusive('\n') {
        end += line.len();
        if line.contains(text) {
          self.log_position.set(end);
          return log[position..end].to_string();
        }
      }
      assert!(
        start.elapsed() < Duration::from_secs(30),
        "no {text:?} in the log since {position}:\n{log}"
      );
      assert!(
        !self.has_restart_request().await,
        "restarted instead of logging {text:?}:\n{log}"
      );
      attempts += 1;
      if attempts % 200 == 0 {
        self.save_again();
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
  }

  async fn wait_for_restart(&self) {
    let start = Instant::now();
    while tokio::time::timeout(Duration::from_secs(2), self.restart_request())
      .await
      .is_err()
    {
      assert!(
        start.elapsed() < Duration::from_secs(30),
        "no restart:\n{}",
        self.log()
      );
      self.save_again();
    }
  }

  async fn restart_request(&self) {
    let (mut stream, _) = self.parent.accept().await.unwrap();
    let mut token = String::new();
    stream.read_to_string(&mut token).await.unwrap();
    assert_eq!(token, TOKEN);
  }

  async fn has_restart_request(&self) -> bool {
    tokio::time::timeout(Duration::ZERO, self.parent.accept())
      .await
      .is_ok()
  }

  /// Checks that nothing happens.
  async fn stays_quiet(&self) {
    let before = self.log();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(self.log(), before);
    assert!(!self.has_restart_request().await);
  }

  /// Embeds the files that are on disk now.
  fn build(&self) -> (PathBuf, Arc<FileBackedVfs>) {
    let mut builder = VfsBuilder::new();
    let mut dirs = vec![self.dir.clone()];
    while let Some(dir) = dirs.pop() {
      for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
          dirs.push(path);
          continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        let url = Url::from_file_path(&path).unwrap();
        let media_type = MediaType::from_specifier(&url);
        let data = std::fs::read(&path).unwrap();
        let mut maybe_transpiled = None;
        let mut maybe_source_map = None;
        if media_type.is_emittable() && !self.included.contains(&name) {
          let config = crate::binary::nearest_config(&path).unwrap_or_default();
          let options = config["compilerOptions"].as_object().cloned();
          let parsed = deno_ast::parse_program(deno_ast::ParseParams {
            specifier: url,
            text: String::from_utf8(data.clone()).unwrap().into(),
            media_type,
            capture_tokens: false,
            scope_analysis: false,
            maybe_syntax: None,
          })
          .unwrap();
          let (code, source_map) = transpile_for_ende_compile(
            parsed,
            deno_ast::ModuleKind::Esm,
            &transpile_options_from_ende_json(options.unwrap_or_default())
              .unwrap(),
          )
          .unwrap();
          maybe_transpiled = Some(code.into_bytes());
          maybe_source_map = Some(source_map.into_bytes());
        }
        builder
          .add_file_with_data(
            &path,
            AddFileDataOptions {
              data,
              mtime: None,
              maybe_transpiled,
              maybe_source_map,
            },
          )
          .unwrap();
      }
    }
    let case_sensitivity = builder.case_sensitivity();
    let vfs = builder.build();
    let vfs_root = self.dir.join("../ende-compile-app");
    let root = canonicalize_or_same(self.dir.join(".."))
      .join(vfs_root.file_name().unwrap());
    let vfs = FileBackedVfs::new(
      Cow::Owned(vfs.files.concat()),
      VfsRoot {
        dir: VirtualDirectory {
          name: "ende-compile-app".to_string(),
          entries: vfs.entries,
        },
        root_path: root.clone(),
        start_file_offset: 0,
      },
      case_sensitivity,
    );
    (root, Arc::new(vfs))
  }

  /// Builds and runs the app until it ends.
  async fn run(&self) -> i32 {
    let (root_path, vfs) = self.build();
    let allow_all = || Some(vec![]);
    let data = StandaloneData {
      metadata: Metadata {
        argv: vec![],
        seed: None,
        code_cache_key: None,
        permissions: PermissionsOptions {
          allow_net: allow_all(),
          allow_read: allow_all(),
          allow_write: allow_all(),
          ..Default::default()
        },
        location: None,
        v8_flags: vec![],
        log_level: None,
        ca_stores: None,
        ca_data: None,
        unsafely_ignore_certificate_errors: None,
        env_vars_from_env_file: Default::default(),
        workspace_resolver: SerializedWorkspaceResolver {
          import_map: None,
          jsr_pkgs: vec![],
        },
        entrypoint_key: "main.ts".to_string(),
        preload_modules: vec!["prelude.js".to_string()],
        unstable_config: Default::default(),
        otel_config: Default::default(),
        vfs_case_sensitivity: VfsBuilder::new().case_sensitivity(),
        self_extracting: None,
        app_name: None,
        app_version: None,
        error_reporting_url: None,
        release_base_url: None,
        release_public_key: None,
        app_identifier: None,
        app_origin_host: None,
        desktop_backend: None,
        initial_window: Default::default(),
        desktop_bundle: None,
        dev_source_root: None,
      },
      modules: Arc::new(StandaloneModules::from_vfs(vfs.clone())),
      root_path,
      vfs: vfs.clone(),
    };
    let sys = EndeRtSys::new(vfs);
    let updates = self.updates.clone();
    let options = RunOptions {
      hmr: Some(HmrOptions {
        watch_dir: self.dir.clone(),
        source_root: self.dir.clone(),
        parent: HmrParent {
          addr: self.parent.local_addr().unwrap(),
          token: TOKEN.to_string(),
        },
        on_update: Box::new(move || {
          updates.fetch_add(1, Ordering::SeqCst);
        }),
      }),
      ..Default::default()
    };
    run_with_options(Arc::new(sys.clone()), sys, data, options)
      .await
      .unwrap()
  }

  /// Runs the app while `test` runs, which has to end first.
  async fn test(&self, test: impl Future) {
    tokio::select! {
      biased;
      _ = test => {}
      code = self.run() => panic!("the app ended with {code}:\n{}", self.log()),
    }
  }

  fn updates(&self) -> usize {
    self.updates.load(Ordering::SeqCst)
  }
}

/// A module that accepts its own updates and counts them.
fn counter(version: &str) -> String {
  format!(
    r#"
      const hot = import.meta.hot!;
      const count: number = (hot.data.count ?? 0) + 1;
      log("run {version}", count);
      hot.accept((m?: unknown) => log("accepted", m !== undefined));
      hot.dispose((data: {{ count: number }}) => data.count = count);
      hot.on("vite:error", () => log("vite:error"));
      hot.on("vite:beforeFullReload", () => log("beforeFullReload"));
    "#
  )
}

/// Imports `counter.ts` and keeps the app running.
const MAIN: &str = "import './counter.ts'; setInterval(() => {}, 1000);";

#[tokio::test]
async fn an_accepted_update_keeps_the_app() {
  let app = App::new(&[("main.ts", MAIN), ("counter.ts", &counter("a"))]).await;
  app
    .test(async {
      app.wait_for("ready").await;
      for (version, count) in [("b", 2), ("c", 3)] {
        app.save(&[("counter.ts", &counter(version))]);
        let log = app.wait_for("hmr counter.ts").await;
        assert!(log.contains(&format!("run {version} {count}")), "{log}");
        assert!(log.contains("accepted true"), "{log}");
      }
      assert_eq!(app.updates(), 2);
      app.save_again();
      app.stays_quiet().await;
    })
    .await;
}

#[tokio::test]
async fn restarts_if_nothing_accepts_the_update() {
  let main = |n: u32| format!("{MAIN} globalThis.n = {n};");
  let app =
    App::new(&[("main.ts", &main(1)), ("counter.ts", &counter("a"))]).await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("main.ts", &main(2))]);
      app.wait_for_restart().await;
      app.wait_for("beforeFullReload").await;
      assert_eq!(app.updates(), 0);
      // The build failed, or this wouldn't run any more. Any change of a source
      // file starts another one.
      app.save(&[("unknown.ts", "")]);
      app.wait_for_restart().await;
      // What could be replaced waits for the build as well.
      app.save(&[("counter.ts", &counter("b"))]);
      app.wait_for_restart().await;
      assert!(!app.log().contains("run b"));
    })
    .await;
}

#[tokio::test]
async fn an_error_in_new_code_keeps_the_old_code() {
  for broken in ["const = ;", "throw new Error('broken');"] {
    let app =
      App::new(&[("main.ts", MAIN), ("counter.ts", &counter("a"))]).await;
    app
      .test(async {
        app.wait_for("ready").await;
        app.save(&[("counter.ts", broken)]);
        let log = app.wait_for("vite:error").await;
        assert!(log.contains("console.error: Failed to reload"), "{log}");
        app.wait_for("accepted false").await;
        app.save_again();
        app.stays_quiet().await;
        assert_eq!(app.updates(), 0);
        app.save(&[("counter.ts", &counter("b"))]);
        app.wait_for("run b 2").await;
      })
      .await;
  }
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
     import.meta.hot!.accept();
     import.meta.hot!.dispose(() => server.shutdown());"
  );
  let app = App::new(&[("main.ts", MAIN), ("counter.ts", &server)]).await;
  app
    .test(async {
      app.wait_for("ready").await;
      let broken = format!("{server} throw new Error('oh no');");
      app.save(&[("counter.ts", &broken)]);
      app.wait_for("Failed to reload").await;
      app.save(&[("counter.ts", &format!("{server} log('fixed');"))]);
      app.wait_for_restart().await;
    })
    .await;
}

/// The build would only fail with the same error.
#[tokio::test]
async fn a_syntax_error_is_no_reason_to_build() {
  let app = App::new(&[("main.ts", MAIN), ("counter.ts", &counter("a"))]).await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("main.ts", "const = ;")]);
      app.stays_quiet().await;
      app.save(&[("main.ts", &format!("{MAIN} log();"))]);
      app.wait_for_restart().await;
    })
    .await;
}

/// The other file has to be applied once the error is gone, whichever way.
#[tokio::test]
async fn an_error_holds_back_the_files_saved_with_it() {
  let main = "import './a.ts'; import './counter.ts'; setInterval(() => {});";
  let a = "import.meta.hot!.accept();";
  let app = App::new(&[
    ("main.ts", main),
    ("a.ts", a),
    ("counter.ts", &counter("a")),
  ])
  .await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("a.ts", "const = ;"), ("counter.ts", &counter("b"))]);
      app.wait_for("vite:error").await;
      app.stays_quiet().await;
      assert!(!app.log().contains("run b"));
      app.save(&[("a.ts", a)]);
      app.wait_for("run b 2").await;
    })
    .await;
}

#[tokio::test]
async fn restarts_for_an_import_that_is_not_embedded() {
  for import in ["import './new.ts';", "import(`./new.ts`);"] {
    let app =
      App::new(&[("main.ts", MAIN), ("counter.ts", &counter("a"))]).await;
    app
      .test(async {
        app.wait_for("ready").await;
        let source = format!("{import} {}", counter("b"));
        app.save(&[("new.ts", "log('new');"), ("counter.ts", &source)]);
        app.wait_for_restart().await;
        assert!(!app.log().contains("run b"));
      })
      .await;
  }
}

#[tokio::test]
async fn new_code_can_import_embedded_modules() {
  let app = App::new(&[
    ("main.ts", MAIN),
    ("counter.ts", &counter("a")),
    (
      "other.ts",
      "import './deep.ts'; export type T = 1; log('other');",
    ),
    ("deep.ts", "const deep: string = 'deep'; log(deep);"),
  ])
  .await;
  app
    .test(async {
      app.wait_for("ready").await;
      let source = |version| {
        format!(
          "import './other.ts'; import type {{ X }} from './types.ts'; {}",
          counter(version)
        )
      };
      app.save(&[("counter.ts", &source("b"))]);
      let log = app.wait_for("run b 2").await;
      assert!(log.contains("deep\nother\n"), "{log}");
      app.wait_for("hmr counter.ts").await;
      app.stays_quiet().await;
      // The new module is one of the app's now.
      app.save(&[("deep.ts", "log('deeper');")]);
      app.wait_for("deeper").await;
    })
    .await;
}

/// The embedded copies are old, and what they import isn't checked.
#[tokio::test]
async fn restarts_for_an_import_that_changed_since_the_build() {
  for changed in ["other.ts", "deep.ts"] {
    let app = App::new(&[
      ("main.ts", MAIN),
      ("counter.ts", &counter("a")),
      ("other.ts", "import './deep.ts'; const a: number = 1;"),
      ("deep.ts", "const a: number = 1;"),
    ])
    .await;
    app
      .test(async {
        app.wait_for("ready").await;
        app.save(&[(changed, "log('changed');")]);
        // It isn't loaded.
        app.stays_quiet().await;
        let source = format!("import './other.ts'; {}", counter("b"));
        app.save(&[("counter.ts", &source)]);
        app.wait_for_restart().await;
        assert!(!app.log().contains("run b"));
      })
      .await;
  }
}

#[tokio::test]
async fn restarts_for_an_import_of_a_file_that_was_only_included() {
  let mut app = App::new(&[
    ("main.ts", MAIN),
    ("counter.ts", &counter("a")),
    ("included.ts", "const a: number = 1;"),
  ])
  .await;
  app.included.push("included.ts");
  app
    .test(async {
      app.wait_for("ready").await;
      let source = format!("import './included.ts'; {}", counter("b"));
      app.save(&[("counter.ts", &source)]);
      app.wait_for_restart().await;
    })
    .await;
}

#[tokio::test]
async fn restarts_if_a_module_changed_before_it_was_loaded() {
  let main = "globalThis.load = (name) => import(name);
    setInterval(() => {
      try { Ende.readTextFileSync(GO); } catch { return; }
      import('./later.ts');
    }, 20);";
  let app = App::new(&[("later.ts", "log('later 1');")]).await;
  let go = app.dir.join("../go.txt");
  let go_json = serde_json::Value::from(go.to_str().unwrap()).to_string();
  app.write("main.ts", &main.replace("GO", &go_json));
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("later.ts", "log('later 2');")]);
      app.stays_quiet().await;
      // Loading it has to be enough.
      app.last_saved.take();
      std::fs::write(&go, "").unwrap();
      app.wait_for_restart().await;
    })
    .await;
}

#[tokio::test]
async fn restarts_for_files_used_by_a_worker_or_as_data() {
  let main = "
    import text from './text.txt' with { type: 'text' };
    import data from './data.json' with { type: 'json' };
    new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' })
      .onmessage = (e) => log('worker', e.data, text, data.a);
    import.meta.hot!.accept();";
  let worker = "import './in_worker.ts';
    postMessage(import.meta.hot === undefined);";
  for (name, text) in [
    ("text.txt", "changed"),
    ("data.json", "{ \"a\": 2 }"),
    ("worker.ts", "postMessage(1);"),
    ("in_worker.ts", "postMessage(2);"),
  ] {
    let app = App::new(&[
      ("main.ts", main),
      ("text.txt", "text"),
      ("data.json", "{ \"a\": 1 }"),
      ("worker.ts", worker),
      ("in_worker.ts", ""),
      ("unused.txt", ""),
    ])
    .await;
    app
      .test(async {
        app.wait_for("worker true text 1").await;
        app.save(&[("unused.txt", "changed")]);
        app.stays_quiet().await;
        app.save(&[(name, text)]);
        app.wait_for_restart().await;
      })
      .await;
  }
}

/// It starts with the embedded code.
#[tokio::test]
async fn restarts_if_a_worker_loads_a_replaced_module() {
  let app = App::new(&[
    (
      "main.ts",
      "import './counter.ts';
       addEventListener('hmr', () =>
         new Worker(new URL('./worker.ts', import.meta.url), { type: 'module' }));
       setInterval(() => {}, 1000);",
    ),
    ("counter.ts", "import.meta.hot?.accept();"),
    ("worker.ts", "import './counter.ts';"),
  ])
  .await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("counter.ts", "import.meta.hot?.accept(); log('new');")]);
      app.last_saved.take();
      app.wait_for("new").await;
      app.wait_for_restart().await;
    })
    .await;
}

#[tokio::test]
async fn restarts_while_the_main_module_is_awaiting() {
  let app = App::new(&[
    (
      "main.ts",
      "import './counter.ts'; log('waiting');
       setInterval(() => {}, 1000); await new Promise(() => {});",
    ),
    ("counter.ts", &counter("a")),
  ])
  .await;
  app
    .test(async {
      app.wait_for("waiting").await;
      app.save(&[("counter.ts", &counter("b"))]);
      app.wait_for_restart().await;
      assert!(!app.log().contains("run b"));
    })
    .await;
}

#[tokio::test]
async fn an_update_can_be_invalidated() {
  let source = |version: &str| {
    format!(
      "log('run {version}'); import.meta.hot!.accept(() => {{
         log('invalidate'); import.meta.hot!.invalidate(); }});"
    )
  };
  let app = App::new(&[("main.ts", MAIN), ("counter.ts", &source("a"))]).await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("counter.ts", &source("b"))]);
      app.wait_for_restart().await;
      assert!(app.log().contains("run b\ninvalidate"), "{}", app.log());
    })
    .await;
}

#[tokio::test]
async fn waits_for_modules_that_are_still_running() {
  let source = |version: &str| {
    format!(
      "import.meta.hot!.accept(); log('start {version}');
       await new Promise((r) => setTimeout(r, 500)); log('end {version}');"
    )
  };
  let app = App::new(&[
    (
      "main.ts",
      "import('./slow.ts'); setInterval(() => {}, 1000);",
    ),
    ("slow.ts", &source("a")),
  ])
  .await;
  app
    .test(async {
      app.wait_for("start a").await;
      app.save(&[("slow.ts", &source("b"))]);
      let log = app.wait_for("end b").await;
      assert_eq!(log.replace("ready\n", ""), "end a\nstart b\nend b\n");
    })
    .await;
}

#[tokio::test]
async fn restarts_if_an_update_hangs_and_files_change_again() {
  let app = App::new(&[
    ("main.ts", MAIN),
    ("counter.ts", "import.meta.hot!.accept();"),
  ])
  .await;
  app
    .test(async {
      app.wait_for("ready").await;
      let hangs = "log('hangs'); await new Promise(() => {});";
      app.save(&[("counter.ts", hangs)]);
      app.wait_for("hangs").await;
      app.save_again();
      tokio::time::sleep(UPDATE_TIMEOUT * 2).await;
      assert!(!app.has_restart_request().await);
      app.save(&[("counter.ts", &counter("b"))]);
      app.wait_for_restart().await;
    })
    .await;
}

#[tokio::test]
async fn stack_traces_have_the_positions_of_the_code_that_runs() {
  // Transpiling removes the interface and its lines.
  let source = |lines: usize| {
    let fields = "  a: string;\n".repeat(lines);
    format!(
      "interface A {{\n{fields}}}\nlog(new Error('trace').stack);
       import.meta.hot!.accept();"
    )
  };
  let app = App::new(&[("main.ts", MAIN), ("counter.ts", &source(1))]).await;
  app
    .test(async {
      app.wait_for("counter.ts:4:").await;
      app.wait_for("ready").await;
      app.save(&[("counter.ts", &source(7))]);
      app.wait_for("counter.ts:10:").await;
      app.save(&[("counter.ts", "const = ;")]);
      app.wait_for("Failed to reload").await;
      app.save(&[("counter.ts", &source(3))]);
      app.wait_for("counter.ts:6:").await;
    })
    .await;
}

#[tokio::test]
async fn stack_traces_are_right_again_after_a_failed_update() {
  let main = r#"
    import { fail } from "./a.ts";
    const trace = () => {
      try {
        fail();
      } catch (error) {
        log("at", (error as Error).stack!.match(/a\.ts:\d+/)![0]);
      }
    };
    setInterval(trace, 20);
    import.meta.hot!.accept("./a.ts", () => {});
    // The old code isn't back yet. What this looks up must not be remembered.
    import.meta.hot!.on("vite:error", trace);
  "#;
  // Transpiling removes the interface and its lines.
  let module = "interface A {\n  a: string;\n}\nexport function fail() {
    throw new Error();\n}";
  let app = App::new(&[("main.ts", main), ("a.ts", module)]).await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.wait_for("at a.ts:5").await;
      app.save(&[("a.ts", "const = ;")]);
      app.wait_for("Failed to reload").await;
      app.wait_for("at a.ts:5").await;
    })
    .await;
}

const JSX: &str = "
  const h = (...args) => args.join();
  const view: string = <p class=\"VERSION\">text</p>;
  log(view);
  import.meta.hot!.accept();";

#[tokio::test]
async fn transpiles_with_the_options_of_the_project() {
  let config =
    r#"{ "compilerOptions": { "jsx": "react", "jsxFactory": "h" } }"#;
  let app = App::new(&[
    ("ende.json", config),
    (
      "main.ts",
      "import './view.tsx'; setInterval(() => {}, 1000);",
    ),
    ("view.tsx", JSX),
  ])
  .await;
  app
    .test(async {
      app.wait_for("ready").await;
      app.save(&[("view.tsx", &JSX.replace("VERSION", "new"))]);
      app.wait_for("p,[object Object],text").await;
      app.wait_for("hmr view.tsx").await;
      // The embedded modules have the options of the build.
      app.write("ende.json", &config.replace("\"h\"", "\"k\""));
      app.save(&[("view.tsx", &JSX.replace("VERSION", "newer"))]);
      app.wait_for_restart().await;
    })
    .await;
}

/// [`DesktopHmrRunner::run_during_load`] is dropped when the main module has
/// finished, which can be right after it asked for a restart.
#[tokio::test]
async fn a_restart_request_can_not_be_cancelled() {
  let app = App::new(&[]).await;
  let parent = HmrParent {
    addr: app.parent.local_addr().unwrap(),
    token: TOKEN.to_string(),
  };
  let _ = parent.request_restart().now_or_never();
  tokio::time::timeout(Duration::from_secs(5), app.restart_request())
    .await
    .expect("no restart request");
}

#[test]
fn uncaught_errors_are_reported() {
  let (tx, mut rx) = mpsc::unbounded_channel();
  let mut report = |method: &str| {
    let content = serde_json::json!({
      "method": method,
      "params": {
        "exceptionDetails": {
          "text": "Uncaught",
          "exception": { "description": "Error: broken" },
        },
      },
    });
    let msg = ende_core::InspectorMsg {
      kind: ende_core::InspectorMsgKind::Notification,
      content: content.to_string(),
    };
    report_exception(&tx, msg);
    rx.try_recv().ok().map(|err| err.to_string())
  };
  assert_eq!(
    report("Runtime.exceptionThrown").as_deref(),
    Some("Uncaught Error: broken")
  );
  assert_eq!(report("Runtime.consoleAPICalled"), None);
}

// Decisions that don't need a running app.

/// The files of an app that loaded all of them.
struct Files {
  app: App,
  files: LoadedFiles,
}

impl Files {
  async fn new(files: &[(&str, &str)]) -> Self {
    let app = App::new(files).await;
    let (_, vfs) = app.build();
    let (event_tx, _) = mpsc::unbounded_channel();
    let shared =
      SharedModuleLoaderState::for_testing(vfs, HotModules::new(event_tx));
    let mut this = Self {
      files: LoadedFiles {
        watch_dir: app.dir.clone(),
        embedded: EmbeddedModules {
          shared: Arc::new(shared),
          source_root: app.dir.clone(),
        },
        loaded: Default::default(),
        out_of_date: Default::default(),
        unapplied: Default::default(),
      },
      app,
    };
    let loaded = files.iter().map(|(name, _)| this.load(name)).collect();
    assert_eq!(this.files.take_in(loaded), Decision::Nothing);
    this
  }

  fn url(&self, name: &str) -> Url {
    Url::from_file_path(self.files.embedded.shared.vfs.root().join(name))
      .unwrap()
  }

  /// Loads an embedded module.
  fn load(&self, name: &str) -> HmrEvent {
    let specifier = self.url(name);
    let modules = &self.files.embedded.shared.modules;
    let hash = hash_source(&modules.read(&specifier).unwrap().unwrap().data);
    HmrEvent::Loaded(LoadedFile {
      specifier,
      hash,
      is_embedded: true,
      is_replaceable: true,
    })
  }

  fn save(&mut self, files: &[(&str, &str)]) -> Decision {
    self.app.save(files);
    let changed = files.iter().map(|(name, _)| self.app.dir.join(name));
    self.files.take_in(changed.map(HmrEvent::Changed).collect())
  }

  fn update(&self, names: &[&str]) -> Decision {
    Decision::Update(names.iter().map(|name| self.url(name)).collect())
  }
}

#[tokio::test]
async fn finds_the_embedded_module_of_a_file() {
  let mut files = Files::new(&[("src/a.ts", "a"), ("b.ts", "b")]).await;
  assert_eq!(
    files.save(&[("src/a.ts", "a2")]),
    files.update(&["src/a.ts"])
  );
  let outside = Path::new("/elsewhere/a.ts");
  assert_eq!(files.files.embedded.path_on_disk(outside), None);
  let on_disk = Url::from_file_path(files.app.dir.join("src/a.ts")).unwrap();
  let message = format!("{} changed", files.url("src/a.ts"));
  assert_eq!(
    files.files.embedded.name_on_disk(&message),
    format!("{on_disk} changed")
  );
}

#[tokio::test]
async fn a_file_with_a_known_content_is_no_change() {
  let mut files = Files::new(&[("a.ts", "a")]).await;
  assert_eq!(files.save(&[("a.ts", "a")]), Decision::Nothing);
  assert_eq!(files.save(&[("a.ts", "b")]), files.update(&["a.ts"]));
  // It failed, and would again.
  assert_eq!(files.save(&[("a.ts", "b")]), Decision::Nothing);
  assert_eq!(files.save(&[("a.ts", "c")]), files.update(&["a.ts"]));
  files.files.applied();
  assert_eq!(files.save(&[("a.ts", "c")]), Decision::Nothing);
  // This isn't the running version any more.
  assert_eq!(files.save(&[("a.ts", "a")]), files.update(&["a.ts"]));
}

#[tokio::test]
async fn reverting_a_file_clears_its_state() {
  let mut files = Files::new(&[("a.ts", "a"), ("b.ts", "b")]).await;
  files.save(&[("a.ts", "a2")]);
  files.files.give_up();
  assert_eq!(files.save(&[("a.ts", "a")]), Decision::Nothing);
  assert_eq!(files.save(&[("new.ts", "")]), Decision::Nothing);
  assert_eq!(files.save(&[("b.ts", "b2")]), files.update(&["b.ts"]));
  // `b.ts` still waits.
  files.save(&[("a.ts", "a2")]);
  assert_eq!(files.save(&[("a.ts", "a")]), files.update(&["b.ts"]));
}

#[tokio::test]
async fn any_source_change_retries_a_failed_build() {
  let mut files = Files::new(&[("a.ts", "a")]).await;
  files.save(&[("a.ts", "a2")]);
  files.files.give_up();
  assert!(matches!(
    files.save(&[("new.ts", "")]),
    Decision::Restart(_)
  ));
  for ignored in ["new.txt", "node_modules/a.js", ".next/a.js"] {
    assert_eq!(files.save(&[(ignored, "")]), Decision::Nothing);
  }
}

/// The files that need the build are the same as before.
#[tokio::test]
async fn loading_a_module_does_not_repeat_a_failed_build() {
  let mut files = Files::new(&[("a.ts", "a"), ("b.ts", "b")]).await;
  files.save(&[("a.ts", "a2")]);
  files.files.give_up();
  files.files.loaded.remove(&files.app.dir.join("b.ts"));
  let loaded = vec![files.load("a.ts"), files.load("b.ts")];
  assert_eq!(files.files.take_in(loaded), Decision::Nothing);
}

#[tokio::test]
async fn a_removed_file_is_a_restart() {
  let mut files = Files::new(&[("a.ts", "a")]).await;
  let path = files.app.dir.join("a.ts");
  std::fs::remove_file(&path).unwrap();
  let decision = files.files.take_in(vec![HmrEvent::Changed(path)]);
  assert!(matches!(decision, Decision::Restart(r) if r.contains("removed")));
}

/// The watcher may name it differently, and it can't be canonicalized any more.
#[cfg(unix)]
#[tokio::test]
async fn a_removed_file_is_found_by_another_path() {
  let mut files = Files::new(&[("a.ts", "a")]).await;
  let link = files.app.dir.join("../link");
  std::os::unix::fs::symlink(&files.app.dir, &link).unwrap();
  std::fs::remove_file(files.app.dir.join("a.ts")).unwrap();
  let events = vec![HmrEvent::Changed(link.join("a.ts"))];
  let decision = files.files.take_in(events);
  assert!(matches!(decision, Decision::Restart(r) if r.contains("removed")));
}

#[tokio::test]
async fn a_file_that_is_also_used_otherwise_is_a_restart() {
  let mut files = Files::new(&[("a.ts", "a")]).await;
  let HmrEvent::Loaded(mut file) = files.load("a.ts") else {
    unreachable!()
  };
  file.is_replaceable = false;
  let again = files.load("a.ts");
  let events = vec![HmrEvent::Loaded(file), again];
  assert_eq!(files.files.take_in(events), Decision::Nothing);
  assert!(matches!(
    files.save(&[("a.ts", "a2")]),
    Decision::Restart(_)
  ));
}

#[tokio::test]
async fn new_code_can_be_undone() {
  let files = Files::new(&[("a.ts", "const a: number = 1;")]).await;
  let hot = files.files.embedded.shared.hot.as_ref().unwrap();
  let url = files.url("a.ts");
  let new = |n: u32| {
    let source = format!("const a: number = {n};");
    let module = files
      .files
      .embedded
      .new_code(&url, source.as_bytes())
      .unwrap();
    [(url.clone(), module)]
  };
  let running = || hot.get(&url).map(|module| module.code.unwrap().text);
  let first = hot.replace(new(2));
  assert_eq!(running().as_deref(), Some("const a = 2;\n"));
  assert!(hot.get(&url).unwrap().source_map().is_some());
  let second = hot.replace(new(3));
  assert_eq!(running().as_deref(), Some("const a = 3;\n"));
  hot.undo(second);
  assert_eq!(running().as_deref(), Some("const a = 2;\n"));
  hot.undo(first);
  assert_eq!(running(), None);
}

fn module(embedded: bool, source: &[u8]) -> LoadedModule {
  LoadedModule {
    specifiers: Default::default(),
    embedded,
    replaceable: embedded,
    hash: hash_source(source),
  }
}

#[test]
fn changed_loaded_module_is_out_of_date() {
  assert!(is_out_of_date(Some(&module(true, b"old")), Some(b"new")));
  assert!(is_out_of_date(Some(&module(false, b"old")), Some(b"new")));
}

#[test]
fn file_v8_has_not_loaded_is_ignored() {
  assert!(!is_out_of_date(None, Some(b"new")));
  assert!(!is_out_of_date(None, None));
}

#[test]
fn removed_embedded_module_is_out_of_date() {
  assert!(is_out_of_date(Some(&module(true, b"old")), None));
}

#[test]
fn removed_temporary_module_is_ignored() {
  assert!(!is_out_of_date(Some(&module(false, b"old")), None));
}

#[test]
fn module_saved_without_a_change_is_up_to_date() {
  assert!(!is_out_of_date(Some(&module(true, b"same")), Some(b"same")));
}

#[test]
fn tool_output_is_told_by_its_directory() {
  assert!(is_tool_output(Path::new(".next/server/page.js")));
  assert!(is_tool_output(Path::new(
    "web/node_modules/.vite-temp/a.mjs"
  )));
  assert!(!is_tool_output(Path::new("src/main.ts")));
}
