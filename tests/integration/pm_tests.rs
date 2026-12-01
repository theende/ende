// Copyright 2018-2026 the Deno authors. MIT license.

use serde_json::json;
use test_util::TestContextBuilder;
use test_util::assert_contains;
use test_util::env_vars_for_jsr_npm_tests;
use test_util::pty::Pty;
use test_util::test;

#[test]
fn add_basic() {
  let starting_ende_json = json!({
    "name": "@foo/bar",
    "version": "1.0.0",
    "exports": "./mod.ts",
  });
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();
  temp_dir.join("ende.json").write_json(&starting_ende_json);

  let output = context.new_command().args("add jsr:@endetest/add").run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir.join("ende.json").assert_matches_json(json!({
    "name": "@foo/bar",
    "version": "1.0.0",
    "exports": "./mod.ts",
    "imports": {
      "@endetest/add": "jsr:@endetest/add@^1.0.0"
    }
  }));
}

#[test]
fn add_basic_no_ende_json() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();

  let output = context.new_command().args("add jsr:@endetest/add").run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  // Don't use `assert_matches_json` to ensure the file is properly formatted.
  let expected = r#"{
  "imports": {
    "@endetest/add": "jsr:@endetest/add@^1.0.0"
  }
}
"#;
  temp_dir.join("ende.json").assert_matches_text(expected);
}

#[test]
fn add_basic_with_empty_ende_json() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir();
  temp_dir.write("ende.json", "");

  let output = context.new_command().args("add jsr:@endetest/add").run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir
    .path()
    .join("ende.json")
    .assert_matches_json(json!({
      "imports": {
        "@endetest/add": "jsr:@endetest/add@^1.0.0"
      }
    }));
}

#[test]
fn add_version_contraint() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();

  let output = context.new_command().args("add jsr:@endetest/add@1").run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir.join("ende.json").assert_matches_json(json!({
    "imports": {
      "@endetest/add": "jsr:@endetest/add@^1.0.0"
    }
  }));
}

#[test]
fn add_tilde() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();

  let output = context.new_command().args("add jsr:@endetest/add@~1").run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir.join("ende.json").assert_matches_json(json!({
    "imports": {
      "@endetest/add": "jsr:@endetest/add@~1.0.0"
    }
  }));
}

#[test]
fn add_save_exact() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();

  let output = context
    .new_command()
    .args("add jsr:@endetest/add --save-exact")
    .run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir.join("ende.json").assert_matches_json(json!({
    "imports": {
      "@endetest/add": "jsr:@endetest/add@1.0.0"
    }
  }));
}

#[test]
fn add_exact_alias() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();

  let output = context
    .new_command()
    .args("add jsr:@endetest/add --exact")
    .run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir.join("ende.json").assert_matches_json(json!({
    "imports": {
      "@endetest/add": "jsr:@endetest/add@1.0.0"
    }
  }));
}

#[test]
fn add_multiple() {
  let starting_ende_json = json!({
    "name": "@foo/bar",
    "version": "1.0.0",
    "exports": "./mod.ts",
  });
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir().path();
  temp_dir.join("ende.json").write_json(&starting_ende_json);

  let output = context
    .new_command()
    .args("add jsr:@endetest/add jsr:@endetest/subset-type-graph")
    .run();
  output.assert_exit_code(0);
  let output = output.combined_output();
  assert_contains!(output, "Add jsr:@endetest/add");
  temp_dir.join("ende.json").assert_matches_json(json!({
    "name": "@foo/bar",
    "version": "1.0.0",
    "exports": "./mod.ts",
    "imports": {
      "@endetest/add": "jsr:@endetest/add@^1.0.0",
      "@endetest/subset-type-graph": "jsr:@endetest/subset-type-graph@^0.1.0"
    }
  }));
}

// (Ende only.) `ende add` runs in parallel each keep their dependency: the
// read-modify-write of ende.json and ende.lock is under a file lock.
#[test]
fn add_in_parallel_keeps_every_dependency() {
  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir();
  let original = "{\n  \"imports\": {}\n}\n";
  temp_dir.write("ende.json", original);

  let packages = ["add", "subtract", "echo", "create", "markdown"];
  let children = packages
    .iter()
    .map(|name| {
      context
        .new_command()
        .args_vec(["add", &format!("jsr:@endetest/{name}")])
        .spawn_with_piped_output()
    })
    .collect::<Vec<_>>();
  for child in children {
    let output = child
      .wait_with_output_and_timeout(std::time::Duration::from_secs(120))
      .unwrap();
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
  }

  let config = temp_dir.path().join("ende.json").read_json_value();
  let lock = temp_dir.path().join("ende.lock").read_json_value();
  for name in packages {
    let key = format!("@endetest/{name}");
    assert!(config["imports"].get(&key).is_some(), "{key} in {config}");
    assert!(
      lock["specifiers"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.starts_with(&format!("jsr:{key}@"))),
      "{key} in {lock}"
    );
  }
}

// (Ende only.) An interrupt during the download puts ende.json back the way
// it was, byte for byte, and doesn't write ende.lock.
#[cfg(unix)]
#[test]
fn add_interrupted_during_download_leaves_config_unchanged() {
  use nix::sys::signal::Signal;

  for signal in [Signal::SIGINT, Signal::SIGTERM] {
    let (registry_url, hung) = registry_that_hangs_on("/mod.ts");
    let context = pm_context_builder().env("JSR_URL", &registry_url).build();
    let temp_dir = context.temp_dir();
    // Formatting that a rewrite wouldn't keep.
    let original = "{ \"imports\": {  } }";
    temp_dir.write("ende.json", original);

    let child = context
      .new_command()
      .args("add jsr:@endetest/add")
      .spawn_with_piped_output();
    hung
      .recv_timeout(std::time::Duration::from_secs(60))
      .expect("the download of mod.ts never started");
    nix::sys::signal::kill(
      nix::unistd::Pid::from_raw(child.id() as i32),
      signal,
    )
    .unwrap();
    let output = child
      .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
      .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    // 128 + the signal, as if it had not been caught.
    assert_eq!(
      output.status.code(),
      Some(128 + signal as i32),
      "{signal}: {stderr}"
    );
    assert_contains!(stderr, "Cancelled. ende.json was not changed.");
    assert_eq!(
      temp_dir.read_to_string("ende.json"),
      original,
      "{signal}: {stderr}"
    );
    assert!(!temp_dir.path().join("ende.lock").exists(), "{signal}");
  }
}

// (Ende only.) A download that fails after ende.json was written (here it
// times out) puts ende.json back too.
#[test]
fn add_failed_download_leaves_config_unchanged() {
  let (registry_url, _hung) = registry_that_hangs_on("/mod.ts");
  let context = pm_context_builder().env("JSR_URL", &registry_url).build();
  let temp_dir = context.temp_dir();
  let original = "{ \"imports\": {  } }";
  temp_dir.write("ende.json", original);

  let output = context
    .new_command()
    .args("add --http-timeout=1 jsr:@endetest/add")
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, "Add jsr:@endetest/add@1.0.0");
  assert_contains!(text, "No response within 1s");
  assert_eq!(temp_dir.read_to_string("ende.json"), original, "{text}");
  assert!(!temp_dir.path().join("ende.lock").exists());
}

// (Ende only.) `ende install` and `ende add` run at the same time take turns:
// the install, which started first and read ende.lock first, doesn't write
// back its copy over the entries `add` wrote.
#[test]
fn install_and_add_in_parallel_keep_every_lock_entry() {
  let (registry_url, held, release) =
    registry_that_holds_first("/subtract/1.0.0/mod.ts");
  let context = pm_context_builder().env("JSR_URL", &registry_url).build();
  let temp_dir = context.temp_dir();
  temp_dir.write(
    "ende.json",
    r#"{ "imports": { "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
  );

  // `install` reads ende.json and ende.lock, then waits on the download.
  let install = context
    .new_command()
    .arg("install")
    .spawn_with_piped_output();
  held
    .recv_timeout(std::time::Duration::from_secs(60))
    .expect("the install never started downloading");
  let mut add = context
    .new_command()
    .args("add jsr:@endetest/add")
    .spawn_with_piped_output();
  // Give `add` the time to finish (it must wait for the install instead).
  let start = std::time::Instant::now();
  while add.try_wait().unwrap().is_none()
    && start.elapsed() < std::time::Duration::from_secs(5)
  {
    std::thread::sleep(std::time::Duration::from_millis(100));
  }
  release.send(()).unwrap();
  for child in [install, add] {
    let output = child
      .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
      .unwrap();
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
  }

  let config = temp_dir.path().join("ende.json").read_json_value();
  assert!(config["imports"].get("@endetest/add").is_some(), "{config}");
  let lock = temp_dir.path().join("ende.lock").read_json_value();
  for name in ["add", "subtract"] {
    assert!(
      lock["specifiers"]
        .as_object()
        .unwrap()
        .keys()
        .any(|k| k.starts_with(&format!("jsr:@endetest/{name}@"))),
      "{name} in {lock}"
    );
  }
  let workspace_deps = lock["workspace"]["dependencies"].to_string();
  assert!(workspace_deps.contains("jsr:@endetest/add@"), "{lock}");
}

// (Ende only.) Runs `ende check main.ts` (main.ts imports `@endetest/echo`,
// which no config names) until it has read ende.lock and is downloading
// echo, then `change` (a whole command), then lets the check finish and write
// ende.lock. Returns the lockfile as it is at the end. (Not `ende cache`: that
// is `ende install --entrypoint`, which holds the workspace lock throughout.)
fn stale_cache_write_after(
  start_config: &str,
  change: &str,
) -> serde_json::Value {
  let (output, lock) = stale_check_after(start_config, |context| {
    let output = context.new_command().args(change).run();
    output.assert_exit_code(0);
    output.skip_output_check();
  });
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  serde_json::from_str(&lock.unwrap()).unwrap()
}

/// (Ende only.) Like `stale_cache_write_after`, with any `change`. Returns
/// the check's output and ende.lock's text at the end.
fn stale_check_after(
  start_config: &str,
  change: impl FnOnce(&test_util::TestContext),
) -> (std::process::Output, Option<String>) {
  let (registry_url, held, release) =
    registry_that_holds_first("/echo/1.0.0/mod.ts");
  let context = pm_context_builder().env("JSR_URL", &registry_url).build();
  let temp_dir = context.temp_dir();
  temp_dir.write("ende.json", start_config);
  temp_dir.write("main.ts", "import \"jsr:@endetest/echo\";\n");
  let output = context.new_command().arg("install").run();
  output.assert_exit_code(0);
  output.skip_output_check();

  let check = context
    .new_command()
    .args("check main.ts")
    .spawn_with_piped_output();
  held
    .recv_timeout(std::time::Duration::from_secs(60))
    .expect("the check never started downloading");
  change(&context);
  release.send(()).unwrap();
  let output = check
    .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
    .unwrap();
  let lock = std::fs::read_to_string(temp_dir.path().join("ende.lock")).ok();
  (output, lock)
}

// (Ende only.) A lockfile written meanwhile by a newer Ende (or that can't be
// read) is not overwritten: the write fails and says why.
#[test]
fn stale_lockfile_write_refuses_a_newer_lockfile() {
  let newer = "{ \"version\": \"6\" }\n";
  let (output, lock) = stale_check_after(
    r#"{ "imports": { "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
    |context| context.temp_dir().write("ende.lock", newer),
  );
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert!(!output.status.success(), "{stderr}");
  assert_contains!(stderr, "ende.lock");
  assert_contains!(stderr, "newer version of Ende");
  assert_eq!(lock.as_deref(), Some(newer));
}

// (Ende only.) A lockfile deleted meanwhile gets only this process's own
// changes back, not the entries it had read.
#[test]
fn stale_lockfile_write_after_a_delete_writes_only_its_changes() {
  let (output, lock) = stale_check_after(
    r#"{ "imports": { "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
    |context| {
      std::fs::remove_file(context.temp_dir().path().join("ende.lock")).unwrap()
    },
  );
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  let lock: serde_json::Value = serde_json::from_str(&lock.unwrap()).unwrap();
  assert!(lock_has_specifier(&lock, "@endetest/echo"), "{lock}");
  assert!(!lock_has_specifier(&lock, "@endetest/subtract"), "{lock}");
}

// (Ende only.) A lockfile emptied meanwhile (to `{}`, or anything without a
// version) is treated as deleted: only this process's own changes go in.
#[test]
fn stale_lockfile_write_after_emptying_writes_only_its_changes() {
  for emptied in ["{}", "{ \"remote\": {} }"] {
    let (output, lock) = stale_check_after(
      r#"{ "imports": { "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
      |context| context.temp_dir().write("ende.lock", emptied),
    );
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
    let lock: serde_json::Value = serde_json::from_str(&lock.unwrap()).unwrap();
    assert!(lock_has_specifier(&lock, "@endetest/echo"), "{lock}");
    assert!(!lock_has_specifier(&lock, "@endetest/subtract"), "{lock}");
  }
}

// (Ende only.) When `add` fails, an edit made to ende.json while it ran is
// left alone, whether `add` had written the file yet or not.
#[test]
fn add_failure_keeps_edits_made_meanwhile() {
  for (hang, wrote_first) in [("/mod.ts", true), ("/meta.json", false)] {
    let (registry_url, hung) = registry_that_hangs_on(hang);
    let context = pm_context_builder().env("JSR_URL", &registry_url).build();
    let temp_dir = context.temp_dir();
    temp_dir.write("ende.json", "{ \"imports\": {  } }");
    let child = context
      .new_command()
      .args("add --http-timeout=2 jsr:@endetest/add")
      .spawn_with_piped_output();
    hung
      .recv_timeout(std::time::Duration::from_secs(60))
      .expect("add never reached the held request");
    let edited = "{ \"imports\": {}, \"tasks\": { \"x\": \"echo\" } }\n";
    temp_dir.write("ende.json", edited);
    let output = child
      .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
      .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_eq!(temp_dir.read_to_string("ende.json"), edited, "{stderr}");
    if wrote_first {
      assert_contains!(stderr, "changed while");
    }
  }
}

// (Ende only.) A locks folder that can't be written doesn't stop a lockfile
// write: it goes ahead without the lock and says so once. `add`, which
// needs the lock to protect ende.json, refuses and says where the lock is.
#[cfg(unix)]
#[test]
fn unwritable_locks_folder() {
  use std::os::unix::fs::PermissionsExt;

  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir();
  temp_dir.write("ende.json", "{}\n");
  temp_dir.write("main.ts", "import \"jsr:@endetest/echo\";\n");
  let locks = context.ende_dir().path().join("locks");
  std::fs::create_dir_all(&locks).unwrap();
  std::fs::set_permissions(&locks, std::fs::Permissions::from_mode(0o555))
    .unwrap();

  let output = context.new_command().args("check main.ts").run();
  let text = output.combined_output().to_string();
  let restore = || {
    std::fs::set_permissions(&locks, std::fs::Permissions::from_mode(0o755))
      .unwrap()
  };
  if output.exit_code() != Some(0) {
    restore();
    panic!("{text}");
  }
  assert_contains!(text, locks.to_string_lossy().as_ref());
  assert_contains!(text, "ENDE_DIR");
  assert!(temp_dir.path().join("ende.lock").exists());

  let output = context.new_command().args("add jsr:@endetest/add").run();
  restore();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, locks.to_string_lossy().as_ref());
  assert_contains!(text, "ENDE_DIR");
}

fn lock_has_specifier(lock: &serde_json::Value, name: &str) -> bool {
  lock["specifiers"]
    .as_object()
    .is_some_and(|s| s.keys().any(|k| k.starts_with(&format!("jsr:{name}@"))))
}

// (Ende only.) A command that read ende.lock before a concurrent `ende add`
// keeps what `add` wrote when it writes ende.lock itself: its own changes
// are merged into the file as it is now.
#[test]
fn stale_lockfile_write_keeps_concurrent_add() {
  let lock = stale_cache_write_after(
    r#"{ "imports": { "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
    "add jsr:@endetest/add",
  );
  assert!(lock_has_specifier(&lock, "@endetest/add"), "{lock}");
  assert!(lock_has_specifier(&lock, "@endetest/subtract"), "{lock}");
  // what the check itself added
  assert!(lock_has_specifier(&lock, "@endetest/echo"), "{lock}");
  let workspace_deps = lock["workspace"]["dependencies"].to_string();
  assert!(workspace_deps.contains("jsr:@endetest/add@"), "{lock}");
}

// (Ende only.) Nor does it bring back what a concurrent `ende remove`
// removed.
#[test]
fn stale_lockfile_write_keeps_concurrent_remove() {
  let lock = stale_cache_write_after(
    r#"{ "imports": { "@endetest/add": "jsr:@endetest/add@^1.0.0", "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
    "remove @endetest/add",
  );
  assert!(!lock_has_specifier(&lock, "@endetest/add"), "{lock}");
  assert!(lock["jsr"].get("@endetest/add@1.0.0").is_none(), "{lock}");
  let workspace_deps = lock["workspace"]["dependencies"].to_string();
  assert!(!workspace_deps.contains("@endetest/add"), "{lock}");
  assert!(lock_has_specifier(&lock, "@endetest/subtract"), "{lock}");
  assert!(lock_has_specifier(&lock, "@endetest/echo"), "{lock}");
}

// (Ende only.) A lockfile write that has to wait for another command says
// so at the default log level, then writes once it is its turn.
#[test]
fn lockfile_write_says_when_it_waits() {
  use std::io::BufRead;

  let context = pm_context_builder().build();
  let temp_dir = context.temp_dir();
  temp_dir.write(
    "ende.json",
    r#"{ "imports": { "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0" } }"#,
  );
  temp_dir.write("main.ts", "import \"jsr:@endetest/echo\";\n");
  // The first write creates the lockfile's lock file.
  let output = context.new_command().arg("install").run();
  output.assert_exit_code(0);
  output.skip_output_check();
  let lock_file = std::fs::read_dir(context.ende_dir().path().join("locks"))
    .unwrap()
    .map(|entry| entry.unwrap().path())
    .find(|path| {
      path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("lockfile-")
    })
    .expect("no lockfile lock");
  // Another process (this test) holds it.
  let held = std::fs::File::open(&lock_file).unwrap();
  held.lock().unwrap();

  let mut check = context
    .new_command()
    .args("check main.ts")
    .stderr_piped()
    .spawn()
    .unwrap();
  let (line_tx, line_rx) = std::sync::mpsc::channel();
  let stderr = check.stderr.take().unwrap();
  std::thread::spawn(move || {
    for line in std::io::BufReader::new(stderr).lines() {
      let Ok(line) = line else { break };
      let _ = line_tx.send(line);
    }
  });
  let mut lines = Vec::new();
  let waited = loop {
    match line_rx.recv_timeout(std::time::Duration::from_secs(60)) {
      Ok(line) => {
        let waiting = line.contains("Waiting for another ende command");
        lines.push(line);
        if waiting {
          break true;
        }
      }
      Err(_) => break false,
    }
  };
  held.unlock().unwrap();
  assert!(waited, "{lines:?}");
  assert!(check.wait().unwrap().success(), "{lines:?}");
  let lock = temp_dir.path().join("ende.lock").read_json_value();
  assert!(lock_has_specifier(&lock, "@endetest/subtract"), "{lock}");
  assert!(lock_has_specifier(&lock, "@endetest/echo"), "{lock}");
}

// (Ende only.) `ende outdated --update` that fails after writing ende.json
// (here the new version's download times out) puts ende.json back.
#[test]
fn outdated_update_failed_download_leaves_config_unchanged() {
  let (registry_url, _hung) = registry_that_hangs_on("/add/1.0.0/mod.ts");
  let context = pm_context_builder().env("JSR_URL", &registry_url).build();
  let temp_dir = context.temp_dir();
  let original =
    r#"{ "imports": { "@endetest/add": "jsr:@endetest/add@^0.2.0" } }"#;
  temp_dir.write("ende.json", original);

  let output = context
    .new_command()
    .args("outdated --update --latest --http-timeout=1")
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, "No response within 1s");
  assert_eq!(temp_dir.read_to_string("ende.json"), original, "{text}");
}

// (Ende only.) On a terminal, `ende add` shows what it is fetching while it
// resolves, before the first response arrives.
#[test(flaky)]
fn add_shows_progress_while_resolving() {
  if !Pty::is_supported() {
    return;
  }
  let (registry_url, _hung) = registry_that_hangs_on("/meta.json");
  let context = pm_context_builder().env("JSR_URL", &registry_url).build();
  context
    .new_command()
    .args("add --http-timeout=10 jsr:@endetest/add")
    .with_pty(|mut pty| {
      pty.expect("@endetest/add/meta.json");
    });
}

// (Ende only.) When the terminal closes while `ende add` shows progress, and a
// signal then stops it, it exits as stopped by that signal. Clearing the
// progress bar and printing "Cancelled." fail, as stderr is gone; that used
// to panic, and the panic hook's own printing then aborted (SIGABRT).
#[cfg(unix)]
#[test]
fn add_stopped_after_its_terminal_closed_does_not_abort() {
  use std::io::Read;
  use std::os::unix::process::ExitStatusExt;
  use std::time::Duration;
  use std::time::Instant;

  let (registry_url, _hung) = registry_that_hangs_on("/meta.json");
  let context = pm_context_builder().env("JSR_URL", &registry_url).build();
  let winsize = nix::pty::Winsize {
    ws_row: 50,
    ws_col: 120,
    ws_xpixel: 0,
    ws_ypixel: 0,
  };
  let pty = nix::pty::openpty(Some(&winsize), None).unwrap();
  // No child may inherit these (the stderr of ende is a copy), or closing
  // the main side here wouldn't close the terminal.
  for fd in [&pty.master, &pty.slave] {
    nix::fcntl::fcntl(
      fd,
      nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
    )
    .unwrap();
  }
  // Only stderr is the terminal, so it isn't the child's controlling
  // terminal: closing it sends no SIGHUP.
  let mut child = context
    .new_command()
    .args("add --http-timeout=30 jsr:@endetest/add")
    .env("TERM", "xterm")
    .stderr(std::fs::File::from(pty.slave))
    .spawn()
    .unwrap();
  let pid = nix::unistd::Pid::from_raw(child.id() as i32);
  // Ends the read below if the progress never shows.
  let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
  std::thread::spawn(move || {
    if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
      done_rx.recv_timeout(Duration::from_secs(30))
    {
      let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGKILL);
    }
  });

  // The progress bar shows the request that never gets an answer.
  let mut terminal = std::fs::File::from(pty.master);
  let mut seen = Vec::new();
  let mut buf = [0u8; 1024];
  while !String::from_utf8_lossy(&seen).contains("@endetest/add/meta.json") {
    match terminal.read(&mut buf) {
      Ok(0) | Err(_) => break,
      Ok(n) => seen.extend_from_slice(&buf[..n]),
    }
  }
  drop(done_tx);
  let seen = String::from_utf8_lossy(&seen).to_string();
  assert_contains!(seen, "@endetest/add/meta.json");

  drop(terminal);
  // Long enough for the progress bar to try to redraw (every 120ms).
  std::thread::sleep(Duration::from_millis(300));
  nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM).unwrap();
  let deadline = Instant::now() + Duration::from_secs(30);
  let status = loop {
    if let Some(status) = child.try_wait().unwrap() {
      break status;
    }
    if Instant::now() > deadline {
      let _ = child.kill();
      panic!("ende add didn't exit after SIGTERM");
    }
    std::thread::sleep(Duration::from_millis(20));
  };
  assert_eq!(status.signal(), None, "{status:?}");
  assert_eq!(status.code(), Some(128 + 15), "{status:?}");
}

/// (Ende only.) A JSR registry that forwards to the local test registry,
/// except that it never answers a request whose path ends with
/// `hang_suffix`. The receiver gets a message for each such request.
fn registry_that_hangs_on(
  hang_suffix: &'static str,
) -> (String, std::sync::mpsc::Receiver<()>) {
  registry_proxy(hang_suffix, None)
}

/// (Ende only.) Like [`registry_that_hangs_on`], but only the first request
/// for `hold_suffix` waits, until the returned sender sends; it is then
/// answered. Later ones are answered right away.
fn registry_that_holds_first(
  hold_suffix: &'static str,
) -> (
  String,
  std::sync::mpsc::Receiver<()>,
  std::sync::mpsc::Sender<()>,
) {
  let (release_tx, release_rx) = std::sync::mpsc::channel();
  let (url, held) = registry_proxy(hold_suffix, Some(release_rx));
  (url, held, release_tx)
}

fn registry_proxy(
  suffix: &'static str,
  release: Option<std::sync::mpsc::Receiver<()>>,
) -> (String, std::sync::mpsc::Receiver<()>) {
  use std::io::Read;
  use std::io::Write;
  use std::net::TcpListener;
  use std::net::TcpStream;
  use std::sync::Arc;
  use std::sync::Mutex;
  use std::sync::atomic::AtomicBool;
  use std::sync::atomic::Ordering;

  let release = release.map(|rx| Arc::new(Mutex::new(rx)));
  let held_one = Arc::new(AtomicBool::new(false));

  let upstream = url::Url::parse(&test_util::jsr_registry_url()).unwrap();
  let upstream = format!(
    "{}:{}",
    upstream.host_str().unwrap(),
    upstream.port().unwrap()
  );
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let port = listener.local_addr().unwrap().port();
  let (tx, rx) = std::sync::mpsc::channel();
  std::thread::spawn(move || {
    for stream in listener.incoming() {
      let Ok(mut stream) = stream else {
        return;
      };
      let tx = tx.clone();
      let upstream = upstream.clone();
      let release = release.clone();
      let held_one = held_one.clone();
      std::thread::spawn(move || {
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
          if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
          }
          head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).to_string();
        let path = head.split(' ').nth(1).unwrap_or("/").to_string();
        if path.ends_with(suffix) {
          match &release {
            None => {
              let _ = tx.send(());
              // Hold the connection open without answering.
              std::thread::sleep(std::time::Duration::from_secs(300));
              drop(stream);
              return;
            }
            Some(release) => {
              if !held_one.swap(true, Ordering::SeqCst) {
                let _ = tx.send(());
                let _ = release.lock().unwrap().recv();
              }
            }
          }
        }
        let mut upstream_stream = TcpStream::connect(&upstream).unwrap();
        write!(
          upstream_stream,
          "GET {path} HTTP/1.1\r\nHost: {upstream}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = Vec::new();
        upstream_stream.read_to_end(&mut response).unwrap();
        let _ = stream.write_all(&response);
      });
    }
  });
  (format!("http://127.0.0.1:{port}/"), rx)
}

fn pm_context_builder() -> TestContextBuilder {
  TestContextBuilder::new()
    .use_http_server()
    .envs(env_vars_for_jsr_npm_tests())
    .use_temp_cwd()
}

// (Ende only.) `ende outdated --update --interactive` doesn't hold the
// workspace lock while its picker waits: an `ende add` meanwhile finishes,
// and the chosen update is applied to ende.json as `add` left it.
#[test(flaky)]
fn update_interactive_does_not_hold_the_lock_at_the_picker() {
  if !Pty::is_supported() {
    return;
  }
  let context = pm_context_builder().build();
  context.temp_dir().write(
    "ende.json",
    r#"{"imports": {"@endetest/add": "jsr:@endetest/add@^0.2.0"}}"#,
  );
  context
    .new_command()
    .args("install")
    .run()
    .skip_output_check();
  context
    .new_command()
    .args("update --interactive")
    .with_pty(|mut pty| {
      pty.expect("0.2.0 -> 0.2.1");
      let output = context
        .new_command()
        .args("add jsr:@endetest/subtract")
        .spawn_with_piped_output()
        .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
        .expect("ende add waited for the picker");
      assert!(output.status.success());
      pty.write_raw(" ");
      pty.write_raw("\r");
      pty.expect("Updated");
    });
  context
    .temp_dir()
    .path()
    .join("ende.json")
    .assert_matches_json(json!({
      "imports": {
        "@endetest/add": "jsr:@endetest/add@^0.2.1",
        "@endetest/subtract": "jsr:@endetest/subtract@^1.0.0"
      }
    }));
}

// (Ende only.) An update chosen in the picker for a dependency that changed
// in ende.json meanwhile is skipped, with a warning.
#[test(flaky)]
fn update_interactive_skips_a_dependency_that_changed_meanwhile() {
  if !Pty::is_supported() {
    return;
  }
  let context = pm_context_builder().build();
  context.temp_dir().write(
    "ende.json",
    r#"{"imports": {"@endetest/add": "jsr:@endetest/add@^0.2.0"}}"#,
  );
  context
    .new_command()
    .args("install")
    .run()
    .skip_output_check();
  let changed = r#"{"imports": {"@endetest/add": "jsr:@endetest/add@^1.0.0"}}"#;
  context
    .new_command()
    .args("update --interactive")
    .with_pty(|mut pty| {
      pty.expect("0.2.0 -> 0.2.1");
      context.temp_dir().write("ende.json", changed);
      pty.write_raw(" ");
      pty.write_raw("\r");
      pty.expect("Skipped @endetest/add");
    });
  assert_eq!(context.temp_dir().read_to_string("ende.json"), changed);
}

#[test(flaky)]
fn update_interactive_shows_version_req() {
  if !Pty::is_supported() {
    return;
  }
  let context = pm_context_builder().build();
  // The requirement (`^0.2.0`) resolves to the latest compatible version
  // (`0.2.1`). The interactive picker must show the version requirement being
  // updated (`0.2.0 -> 0.2.1`), not the resolved version on both sides
  // (`0.2.1 -> 0.2.1`). Regression test for
  // https://github.com/denoland/deno/issues/34668
  context.temp_dir().write(
    "ende.json",
    r#"{"imports": {"@endetest/add": "jsr:@endetest/add@^0.2.0"}}"#,
  );
  context
    .new_command()
    .args("install")
    .run()
    .skip_output_check();
  context
    .new_command()
    .args("update --interactive")
    .with_pty(|mut pty| {
      pty.expect("Select which packages to update");
      pty.expect("0.2.0 -> 0.2.1");
    });
}
