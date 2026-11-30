// Copyright 2018-2026 the Deno authors. MIT license.

use test_util::TestContext;
use test_util::TestContextBuilder;
use test_util::test;

// This test only runs on linux, because it hardcodes the XDG_CACHE_HOME env var
// which is only used on linux.
#[cfg(target_os = "linux")]
#[test]
fn xdg_cache_home_dir() {
  let context = TestContext::with_http_server();
  let ende_dir = context.temp_dir();
  let xdg_cache_home = ende_dir.path().join("cache");
  context
    .new_command()
    .env_remove("HOME")
    .env_remove("ENDE_DIR")
    .env_clear()
    .env("XDG_CACHE_HOME", &xdg_cache_home)
    .args(
      "cache --allow-import --reload --no-check http://localhost:4548/subdir/redirects/a.ts",
    )
    .run()
    .skip_output_check()
    .assert_exit_code(0);
  assert!(xdg_cache_home.read_dir().count() > 0);
}

// Regression test for https://github.com/denoland/deno/issues/17299
#[test]
fn cache_put_overwrite() {
  let test_context = TestContextBuilder::new().use_temp_cwd().build();
  let temp_dir = test_context.temp_dir();

  let part_one = r#"
  const req = new Request('http://localhost/abc');
  const res1 = new Response('res1');
  const res2 = new Response('res2');

  const cache = await caches.open('test');

  await cache.put(req, res1);
  await cache.put(req, res2);

  const res = await cache.match(req).then((res) => res?.text());
  console.log(res);
    "#;

  let part_two = r#"
  const req = new Request("http://localhost/abc");
  const res1 = new Response("res1");
  const res2 = new Response("res2");

  const cache = await caches.open("test");

  // Swap the order of put() calls.
  await cache.put(req, res2);
  await cache.put(req, res1);

  const res = await cache.match(req).then((res) => res?.text());
  console.log(res);
      "#;

  temp_dir.write("cache_put.js", part_one);

  let run_command =
    test_context.new_command().args_vec(["run", "cache_put.js"]);

  let output = run_command.run();
  output.assert_matches_text("res2\n");
  output.assert_exit_code(0);

  // The wait will surface the bug as we check last written time
  // when we overwrite a response.
  std::thread::sleep(std::time::Duration::from_secs(1));

  temp_dir.write("cache_put.js", part_two);
  let output = run_command.run();
  output.assert_matches_text("res1\n");
  output.assert_exit_code(0);
}

// (Ende only.) In the data folder, not ENDE_DIR (the cache folder); the
// harness points XDG_DATA_HOME at `xdg_data` there.
#[test]
fn web_cache_is_stored_in_the_data_folder() {
  let test_context = TestContextBuilder::new().use_temp_cwd().build();
  test_context
    .temp_dir()
    .write("main.js", "await caches.open('test');");

  test_context
    .new_command()
    .args("run main.js")
    .run()
    .assert_exit_code(0);

  let web_cache_dir = test_context
    .ende_dir()
    .path()
    .join("xdg_data")
    .join("ende")
    .join("location_data")
    .join("web_cache");
  let storage_dirs = std::fs::read_dir(&web_cache_dir)
    .unwrap()
    .collect::<Result<Vec<_>, _>>()
    .unwrap();
  assert_eq!(storage_dirs.len(), 1);
  assert!(storage_dirs[0].path().join("cache_metadata.db").is_file());
}

#[test]
fn loads_type_graph() {
  let output = TestContext::default()
    .new_command()
    .args("cache --reload -L debug run/type_directives_js_main.js")
    .run();
  output.assert_matches_text("[WILDCARD] - FileFetcher::fetch_no_follow - specifier: file:///[WILDCARD]/subdir/type_reference.d.ts[WILDCARD]");
}

// (Ende only.) On a terminal, the progress bar leaves a line saying what
// was downloaded, and a new ende.lock is named. Without one (the specs),
// neither line shows.
#[test]
fn cache_on_a_terminal_says_what_it_did() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  temp_dir.write("ende.json", "{}");
  temp_dir.write(
    "main.ts",
    "import 'http://localhost:4545/subdir/print_hello.ts';\n",
  );
  context
    .new_command()
    .args("cache --allow-import main.ts")
    .with_pty(|mut console| {
      console.expect("Created ende.lock");
      console.expect("Downloaded 1 file from localhost:4545");
    });
}

// (Ende only.) Only downloads that worked are counted, and nothing is said
// when the command fails. Under `sh`, as above, so all the output is read.
#[cfg(unix)]
#[test]
fn cache_on_a_terminal_counts_no_failed_download() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  context
    .new_command()
    .name("/bin/sh")
    .env("ENDE_BIN", test_util::ende_exe_path().to_string())
    .args_vec([
      "-c",
      "\"$ENDE_BIN\" cache --allow-import http://localhost:4545/no_such_module.ts; echo END-OF-ENDE",
    ])
    .with_pty(|mut console| {
      console.expect("END-OF-ENDE");
      let output = console.all_output();
      assert!(output.contains("Module not found"), "{output}");
      assert!(!output.contains("Downloaded"), "{output}");
    });
}

// (Ende only.) One line for the whole command, though `ende add` resolves
// in several rounds. Run under `sh`, which prints a marker once `ende` has
// exited, so everything it printed has been read before counting.
#[cfg(unix)]
#[test]
fn add_on_a_terminal_says_downloaded_once() {
  let context = TestContextBuilder::for_jsr().use_temp_cwd().build();
  context.temp_dir().write("ende.json", "{}");
  context
    .new_command()
    .name("/bin/sh")
    .env("ENDE_BIN", test_util::ende_exe_path().to_string())
    .args_vec([
      "-c",
      "\"$ENDE_BIN\" add jsr:@endetest/add; echo END-OF-ENDE",
    ])
    .with_pty(|mut console| {
      console.expect("END-OF-ENDE");
      let output = console.all_output();
      assert_eq!(output.matches("Downloaded ").count(), 1, "{output}");
    });
}

// (Ende only.) Ctrl-C while Ende itself works says so, and exits 130.
#[cfg(unix)]
#[test]
fn cache_interrupted_says_cancelled() {
  use std::net::TcpListener;

  // Accepts one connection, says so, and never answers.
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let port = listener.local_addr().unwrap().port();
  let (connected_tx, connected_rx) = std::sync::mpsc::channel();
  std::thread::spawn(move || {
    let mut held = Vec::new();
    for stream in listener.incoming() {
      let Ok(stream) = stream else { return };
      held.push(stream);
      let _ = connected_tx.send(());
    }
  });

  let context = TestContextBuilder::new().use_temp_cwd().build();
  let child = context
    .new_command()
    .args_vec([
      "cache".to_string(),
      "--allow-import".to_string(),
      format!("http://127.0.0.1:{port}/mod.ts"),
    ])
    .spawn_with_piped_output();
  connected_rx
    .recv_timeout(std::time::Duration::from_secs(60))
    .expect("the download never started");
  nix::sys::signal::kill(
    nix::unistd::Pid::from_raw(child.id() as i32),
    nix::sys::signal::Signal::SIGINT,
  )
  .unwrap();
  let output = child
    .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
    .unwrap();
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert_eq!(output.status.code(), Some(130), "{stderr}");
  assert!(stderr.ends_with("Cancelled.\n"), "{stderr}");
}
