// Copyright 2018-2026 the Deno authors. MIT license.

use test_util as util;
use util::TestContext;
use util::TestContextBuilder;
use util::assert_contains;
use util::assert_not_contains;
use util::pty::Pty;
use util::test;

#[test]
fn install_basic() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();

  // ensure a lockfile doesn't get created or updated locally
  temp_dir.write("ende.json", "{}");

  let output = context
    .new_command()
    .args("install --check --name echo_test -g http://localhost:4545/echo.ts")
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run();

  output.assert_exit_code(0);
  let output_text = output.combined_output();
  assert_contains!(output_text, "Successfully installed echo_test");

  // no lockfile should be created locally
  assert!(!temp_dir.path().join("ende.lock").exists());

  let mut file_path = temp_dir.path().join(".ende/bin/echo_test");
  assert!(file_path.exists());

  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }

  let content = file_path.read_to_string();
  // ensure there's a trailing newline so the shell script can be
  // more versatile.
  assert_eq!(content.chars().last().unwrap(), '\n');

  // shim should point to a per-command config in .<name>/ende.json
  let config_dir = temp_dir.path().join(".ende").join("bin").join(".echo_test");
  let config_path = config_dir.join("ende.json");
  assert!(config_path.exists());
  if cfg!(windows) {
    assert_contains!(
      content,
      &format!(
        r#""run" "--check" "--config" "{config_path}" "http://localhost:4545/echo.ts""#
      )
    );
  } else {
    assert_contains!(
      content,
      &format!(
        "run --check --config {config_path} 'http://localhost:4545/echo.ts'"
      )
    );
  }

  // now uninstall
  context
    .new_command()
    .args("uninstall -g echo_test")
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);

  // ensure local lockfile still doesn't exist
  assert!(!temp_dir.path().join("ende.lock").exists());
  // ensure uninstall occurred
  assert!(!file_path.exists());
  // ensure config dir was cleaned up
  assert!(!config_dir.exists());
}

#[test]
fn install_basic_global() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();

  // ensure a lockfile doesn't get created or updated locally
  temp_dir.write("ende.json", "{}");

  let output = context
    .new_command()
    .args(
      "install --global --check --name echo_test http://localhost:4545/echo.ts",
    )
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run();

  output.assert_exit_code(0);
  let output_text = output.combined_output();
  assert_not_contains!(
    output_text,
    "`deno install` behavior will change in Deno 2. To preserve the current behavior use the `-g` or `--global` flag."
  );

  // no lockfile should be created locally
  assert!(!temp_dir.path().join("ende.lock").exists());

  let mut file_path = temp_dir.path().join(".ende/bin/echo_test");
  assert!(file_path.exists());

  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }

  let content = file_path.read_to_string();
  // ensure there's a trailing newline so the shell script can be
  // more versatile.
  assert_eq!(content.chars().last().unwrap(), '\n');

  // shim should point to a per-command config in .<name>/ende.json
  let config_path = temp_dir
    .path()
    .join(".ende")
    .join("bin")
    .join(".echo_test")
    .join("ende.json");
  if cfg!(windows) {
    assert_contains!(
      content,
      &format!(
        r#""run" "--check" "--config" "{config_path}" "http://localhost:4545/echo.ts""#
      )
    );
  } else {
    assert_contains!(
      content,
      &format!(
        "run --check --config {config_path} 'http://localhost:4545/echo.ts'"
      )
    );
  }

  // now uninstall
  context
    .new_command()
    .args("uninstall -g echo_test")
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);

  // ensure local lockfile still doesn't exist
  assert!(!temp_dir.path().join("ende.lock").exists());
  // ensure uninstall occurred
  assert!(!file_path.exists());
}

// Regression test for #32798: a relative `--import-map` passed to a global
// install (typically via `ende task`) must resolve against the user's cwd,
// not the generated `~/.ende/bin/.<name>/` install dir.
#[test]
fn install_global_from_task_with_relative_import_map() {
  let context = TestContextBuilder::new().use_temp_cwd().build();
  let temp_dir = context.temp_dir();

  temp_dir.write(
    "ende.json",
    r#"{
  "tasks": {
    "install": "deno install -A --global --root ./root --import-map imports.json -n test main.ts"
  }
}
"#,
  );
  temp_dir.write(
    "imports.json",
    r#"{
  "imports": {
    "@fixture": "./fixture.ts"
  }
}
"#,
  );
  temp_dir.write("fixture.ts", "export const value = 1;\n");
  temp_dir.write(
    "main.ts",
    "import { value } from \"@fixture\";\nconsole.log(value);\n",
  );

  let output = context.new_command().args("task install").run();

  output.assert_exit_code(0);
  let output_text = output.combined_output();
  assert_contains!(output_text, "Successfully installed test");
  assert_not_contains!(output_text, ".test/imports.json");

  let mut file_path = temp_dir.path().join("root/bin/test");
  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }
  assert!(file_path.exists());
}

// Companion to the regression test above. An absolute `--import-map` is *not*
// affected by the #32798 cwd swap (there is no relative path to re-anchor), so
// this test passes with or without the fix. Its purpose is to guard against a
// future refactor breaking the `resolve_url_or_path` round-trip for absolute
// paths: `main.ts` resolves `@fixture` through the import map during the
// install-time dependency cache, so a mangled path would fail the install here.
#[test]
fn install_global_with_absolute_import_map() {
  let context = TestContextBuilder::new().use_temp_cwd().build();
  let temp_dir = context.temp_dir();

  temp_dir.write(
    "imports.json",
    r#"{
  "imports": {
    "@fixture": "./fixture.ts"
  }
}
"#,
  );
  temp_dir.write("fixture.ts", "export const value = 1;\n");
  temp_dir.write(
    "main.ts",
    "import { value } from \"@fixture\";\nconsole.log(value);\n",
  );

  let import_map_path = temp_dir.path().join("imports.json");
  let output = context
    .new_command()
    .args_vec([
      "install",
      "-A",
      "--global",
      "--root",
      "./root",
      "--import-map",
      import_map_path.to_string().as_str(),
      "-n",
      "test",
      "main.ts",
    ])
    .run();

  output.assert_exit_code(0);
  let output_text = output.combined_output();
  assert_contains!(output_text, "Successfully installed test");

  let mut file_path = temp_dir.path().join("root/bin/test");
  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }
  assert!(file_path.exists());
}

#[test]
fn install_custom_dir_env_var() {
  let context = TestContext::with_http_server();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();

  context
    .new_command()
    .current_dir(util::root_path()) // different cwd
    .args("install --check --name echo_test -g http://localhost:4545/echo.ts")
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", temp_dir_str.as_str()),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);

  let mut file_path = temp_dir.path().join("bin/echo_test");
  assert!(file_path.exists());

  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }

  let content = file_path.read_to_string();
  // shim should point to a per-command config
  let config_path = temp_dir
    .path()
    .join("bin")
    .canonicalize()
    .join(".echo_test")
    .join("ende.json");
  if cfg!(windows) {
    assert_contains!(
      content,
      &format!(
        r#""run" "--check" "--config" "{config_path}" "http://localhost:4545/echo.ts""#
      )
    );
  } else {
    assert_contains!(
      content,
      &format!(
        "run --check --config {config_path} 'http://localhost:4545/echo.ts'"
      )
    );
  }
}

#[test]
fn installer_test_custom_dir_with_bin() {
  let context = TestContext::with_http_server();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();
  let temp_dir_with_bin = temp_dir.path().join("bin").to_string();

  context
    .new_command()
    .current_dir(util::root_path()) // different cwd
    .args("install --check --name echo_test -g http://localhost:4545/echo.ts")
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", temp_dir_with_bin.as_str()),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);

  let mut file_path = temp_dir.path().join("bin/echo_test");
  assert!(file_path.exists());

  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }

  let content = file_path.read_to_string();
  // shim should point to a per-command config
  let config_path = temp_dir
    .path()
    .join("bin")
    .canonicalize()
    .join(".echo_test")
    .join("ende.json");
  if cfg!(windows) {
    assert_contains!(
      content,
      &format!(
        r#""run" "--check" "--config" "{config_path}" "http://localhost:4545/echo.ts""#
      )
    );
  } else {
    assert_contains!(
      content,
      &format!(
        "run --check --config {config_path} 'http://localhost:4545/echo.ts'"
      )
    );
  }
}

#[test]
fn installer_test_local_module_run() {
  let context = TestContext::with_http_server();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();
  let echo_ts_str = util::testdata_path().join("echo.ts").to_string();

  context
    .new_command()
    .current_dir(util::root_path())
    .args_vec([
      "install",
      "-g",
      "--name",
      "echo_test",
      "--root",
      temp_dir_str.as_str(),
      echo_ts_str.as_str(),
      "--",
      "hello",
    ])
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);

  let bin_dir = temp_dir.path().join("bin");
  let mut file_path = bin_dir.join("echo_test");
  if cfg!(windows) {
    file_path = file_path.with_extension("cmd");
  }
  assert!(file_path.exists());
  let output = context
    .new_command()
    .name(&file_path)
    .current_dir(temp_dir.path())
    .args("foo")
    .env("PATH", util::target_dir())
    .run();
  output.assert_matches_text("hello, foo");
  output.assert_exit_code(0);
}

#[test]
fn installer_test_remote_module_run() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  let root_dir = temp_dir.path().join("root");
  let bin_dir = root_dir.join("bin");
  context
    .new_command()
    .args("install --name echo_test --root ./root -g http://localhost:4545/echo.ts -- hello")
    .run()
    .skip_output_check()
    .assert_exit_code(0);
  let mut bin_file_path = bin_dir.join("echo_test");
  if cfg!(windows) {
    bin_file_path = bin_file_path.with_extension("cmd");
  }
  assert!(bin_file_path.exists());
  let output = context
    .new_command()
    .name(&bin_file_path)
    .current_dir(root_dir)
    .args("foo")
    .env("PATH", util::target_dir())
    .run();
  output.assert_matches_text("hello, foo");
  output.assert_exit_code(0);

  // now uninstall with the relative path
  context
    .new_command()
    .args("uninstall -g --root ./root echo_test")
    .run()
    .skip_output_check()
    .assert_exit_code(0);
  assert!(!bin_file_path.exists());
}

#[test]
fn check_local_by_default() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();
  let script_path =
    util::testdata_path().join("./install/check_local_by_default.ts");
  let script_path_str = script_path.to_string_lossy().into_owned();
  context
    .new_command()
    .args_vec(["install", "-g", "--allow-import", script_path_str.as_str()])
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);
}

#[test]
fn check_local_by_default2() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  let temp_dir_str = temp_dir.path().to_string();
  let script_path =
    util::testdata_path().join("./install/check_local_by_default2.ts");
  let script_path_str = script_path.to_string_lossy().into_owned();
  context
    .new_command()
    .args_vec(["install", "-g", "--allow-import", script_path_str.as_str()])
    .envs([
      ("HOME", temp_dir_str.as_str()),
      ("NO_COLOR", "1"),
      ("USERPROFILE", temp_dir_str.as_str()),
      ("ENDE_INSTALL_ROOT", ""),
    ])
    .run()
    .skip_output_check()
    .assert_exit_code(0);
}

#[test]
fn installer_multiple() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let temp_dir = context.temp_dir();
  let root_dir = temp_dir.path().join("root");
  let bin_dir = root_dir.join("bin");
  context
    .new_command()
    .args("install --root ./root -g http://localhost:4545/echo.ts http://localhost:4545/cat.ts")
    .run()
    .assert_matches_text("[WILDCARD]Successfully installed echo[WILDCARD]Successfully installed cat[WILDCARD]")
    .assert_exit_code(0);
  for name in ["echo", "cat"] {
    let mut bin_file_path = bin_dir.join(name);
    if cfg!(windows) {
      bin_file_path = bin_file_path.with_extension("cmd");
    }
    assert!(bin_file_path.exists());
  }
}

#[test]
fn installer_second_module_looks_like_script_argument() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  // in Deno < 3.0, we didn't require `--` before script arguments, so we try
  // to provide a helpful error message for people migrating. Validation
  // happens up-front for the whole entry list, so the migration error fires
  // before any entry is installed.
  context
    .new_command()
    .args("install --root ./root -g http://localhost:4545/echo.ts non_existent")
    .run()
    .assert_matches_text(concat!(
      "error: non_existent is missing a prefix. ",
      "Ende 3.0 requires `--` before script arguments in `ende install -g`. ",
      "Did you mean `ende install -g http://localhost:4545/echo.ts -- non_existent`? ",
      "Or maybe provide a `jsr:` prefix?\n"
    ))
    .assert_exit_code(1);
}

/// Writes a project with one local extension, run once so ende.lock pins
/// it, then widens its grant so `ende install` has a change to approve.
fn extension_project_with_changed_grant(context: &TestContext) {
  let temp_dir = context.temp_dir();
  temp_dir.write(
    "ende.json",
    r#"{ "extensions": { "@acme/fmt": { "source": "./ext/fmt/mod.ts", "permissions": [] } } }"#,
  );
  temp_dir.create_dir_all("ext/fmt");
  temp_dir.write(
    "ext/fmt/mod.ts",
    "export const manifest = { permissions: [] };\nexport function f(): number { return 1; }\n",
  );
  temp_dir.write(
    "main.ts",
    "import { f } from \"extension:@acme/fmt\";\nconsole.log(await f());\n",
  );
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_matches_text(
    "Recorded extension \"@acme/fmt\" in ende.lock; it will run with: no permissions\n1\n",
  );
  temp_dir.write(
    "ende.json",
    r#"{ "extensions": { "@acme/fmt": { "source": "./ext/fmt/mod.ts", "permissions": ["env"] } } }"#,
  );
}

#[test(flaky)]
fn install_asks_before_approving_extension_changes() {
  let context = TestContextBuilder::new().use_temp_cwd().build();
  extension_project_with_changed_grant(&context);

  // Declining leaves the lockfile alone, so runs still refuse.
  context.new_command().arg("install").with_pty(|mut pty| {
    pty.expect("Extension \"@acme/fmt\" changed:");
    pty.expect("Approve these extension changes?");
    pty.write_raw("n\r\n");
    pty.expect("Extension changes not approved.");
  });
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_exit_code(1);
  assert_contains!(output.combined_output(), "changed since ende.lock");

  // Approving records the change, and runs start the extension again.
  context.new_command().arg("install").with_pty(|mut pty| {
    pty.expect("Approve these extension changes?");
    pty.write_raw("y\r\n");
    pty.expect(
      "Recorded the approved changes to extension \"@acme/fmt\" in ende.lock.",
    );
  });
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_matches_text("1\n");
}

/// (Ende only.) Asserts the exit code of a process in a pty once it is done.
/// Windows ptys can't report it.
#[track_caller]
fn assert_pty_exit_code(pty: &mut Pty, expected: i32) {
  if cfg!(unix) {
    assert_eq!(pty.wait_for_exit(), Some(expected));
  }
}

// (Ende only.) No command holds the workspace lock while it waits for a
// person: an `ende check` that writes ende.lock finishes while `ende install`
// sits at its approval question, and what each recorded is kept.
#[test(flaky)]
fn lockfile_write_does_not_wait_for_an_install_at_its_prompt() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  extension_project_with_changed_grant(&context);
  context.temp_dir().write(
    "remote.ts",
    "import \"http://localhost:4545/subdir/print_hello.ts\";\n",
  );

  context.new_command().arg("install").with_pty(|mut pty| {
    pty.expect("Approve these extension changes?");
    let check = context
      .new_command()
      .args("check --allow-import remote.ts")
      .spawn_with_piped_output();
    let output = check
      .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
      .expect("ende check waited for the install");
    assert!(
      output.status.success(),
      "{}",
      String::from_utf8_lossy(&output.stderr)
    );
    pty.write_raw("y\r\n");
    assert_pty_exit_code(&mut pty, 0);
  });
  let lock = context.temp_dir().read_to_string("ende.lock");
  assert_contains!(lock, "http://localhost:4545/subdir/print_hello.ts");
  assert_contains!(lock, "\"env\"");
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_matches_text("1\n");
}

// (Ende only.) --quiet hides logs, not questions: the approval still asks.
#[test(flaky)]
fn install_asks_even_with_quiet() {
  let context = TestContextBuilder::new().use_temp_cwd().build();
  extension_project_with_changed_grant(&context);

  context
    .new_command()
    .args("install --quiet")
    .with_pty(|mut pty| {
      // The change is what the user approves, so it shows with --quiet too.
      pty.expect("Extension \"@acme/fmt\" changed:");
      pty.expect("Approve these extension changes?");
      pty.write_raw("y\r\n");
      assert_pty_exit_code(&mut pty, 0);
    });
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_matches_text("1\n");
}

// (Ende only.) Ctrl-C and `q` cancel: nothing is written, and the exit code
// is the one for SIGINT.
#[test(flaky)]
fn install_cancelled_at_the_prompt_exits_130() {
  for key in ["\x03", "q"] {
    let context = TestContextBuilder::new().use_temp_cwd().build();
    extension_project_with_changed_grant(&context);

    context.new_command().arg("install").with_pty(|mut pty| {
      pty.expect("Approve these extension changes?");
      pty.write_raw(key);
      pty.expect("Cancelled. No changes were approved.");
      assert_pty_exit_code(&mut pty, 130);
    });
    let output = context.new_command().args("run --quiet main.ts").run();
    output.assert_exit_code(1);
    assert_contains!(output.combined_output(), "changed since ende.lock");
  }
}

// (Ende only.) --no-prompt and ENDE_NO_PROMPT turn the question off even in
// a terminal; the refusal names the command that approves.
#[test(flaky)]
fn install_does_not_ask_with_no_prompt() {
  let context = TestContextBuilder::new().use_temp_cwd().build();
  extension_project_with_changed_grant(&context);

  context
    .new_command()
    .args("install --no-prompt")
    .with_pty(|mut pty| {
      pty.expect(
        "Extension changes need approval, and --no-prompt (or ENDE_NO_PROMPT) turns the question off: run `ende install --yes` to approve them. No changes were approved.",
      );
      assert_pty_exit_code(&mut pty, 1);
    });
  context
    .new_command()
    .arg("install")
    .env("ENDE_NO_PROMPT", "1")
    .with_pty(|mut pty| {
      pty.expect("--no-prompt (or ENDE_NO_PROMPT) turns the question off");
      assert_pty_exit_code(&mut pty, 1);
    });
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_exit_code(1);
  assert_contains!(output.combined_output(), "changed since ende.lock");
}

// (Ende only.) `echo y | ende install`: stderr is a terminal but stdin is a
// pipe, so nothing can answer. It must not ask (or read the pipe as an
// answer); it refuses and names `--yes`.
#[cfg(unix)]
#[test(flaky)]
fn install_does_not_ask_when_stdin_is_a_pipe() {
  let context = TestContextBuilder::new().use_temp_cwd().build();
  extension_project_with_changed_grant(&context);

  context
    .new_command()
    .arg("install")
    .with_pty_piped_stdin("y\n", |mut pty| {
      pty.expect(
        "Extension changes need approval: run `ende install` where Ende can ask (stdin and stderr on a terminal) to review them, or `ende install --yes` to approve them. No changes were approved.",
      );
      assert_pty_exit_code(&mut pty, 1);
      assert_not_contains!(pty.all_output(), "Approve these");
    });
  let output = context.new_command().args("run --quiet main.ts").run();
  output.assert_exit_code(1);
  assert_contains!(output.combined_output(), "changed since ende.lock");
}
