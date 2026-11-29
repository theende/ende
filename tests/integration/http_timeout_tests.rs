// Copyright 2018-2026 the Deno authors. MIT license.

// (Ende only.) Network trouble is visible: a server that never answers times
// out with an error that names the URL, and a refused connection is reported
// as one. Only servers on 127.0.0.1 that the test starts itself are used.

use std::net::TcpListener;
use std::time::Duration;
use std::time::Instant;

use test_util::TestContextBuilder;
use test_util::assert_contains;
use test_util::assert_not_contains;
use test_util::env_vars_for_jsr_npm_tests;
use test_util::test;

/// Accepts connections on 127.0.0.1 and never answers. Returns the base URL.
fn start_hanging_server() -> String {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let port = listener.local_addr().unwrap().port();
  std::thread::spawn(move || {
    let mut held = Vec::new();
    for stream in listener.incoming() {
      match stream {
        Ok(stream) => held.push(stream),
        Err(_) => return,
      }
    }
  });
  format!("http://127.0.0.1:{port}/")
}

/// A port on 127.0.0.1 that nothing listens on.
fn refused_url() -> String {
  let listener = TcpListener::bind("127.0.0.1:0").unwrap();
  let port = listener.local_addr().unwrap().port();
  drop(listener);
  format!("http://127.0.0.1:{port}/")
}

fn context() -> test_util::TestContext {
  TestContextBuilder::new()
    .envs(env_vars_for_jsr_npm_tests())
    .use_temp_cwd()
    .build()
}

#[test]
fn run_times_out_on_a_server_that_never_answers() {
  let url = format!("{}mod.ts", start_hanging_server());
  let context = context();

  // the flag
  let start = Instant::now();
  let output = context
    .new_command()
    .args_vec(["run", "--http-timeout=1", "--allow-import", &url])
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, &url);
  assert_contains!(text, "No response within 1s");
  assert_contains!(text, "--http-timeout");
  assert_contains!(text, "ENDE_HTTP_TIMEOUT");
  assert!(start.elapsed() < Duration::from_secs(30), "{text}");

  // the env var
  let output = context
    .new_command()
    .args_vec(["run", "--allow-import", &url])
    .env("ENDE_HTTP_TIMEOUT", "2")
    .run();
  output.assert_exit_code(1);
  assert_contains!(output.combined_output(), "No response within 2s");

  // the flag wins over the env var
  let output = context
    .new_command()
    .args_vec(["run", "--http-timeout=1", "--allow-import", &url])
    .env("ENDE_HTTP_TIMEOUT", "1000")
    .run();
  output.assert_exit_code(1);
  assert_contains!(output.combined_output(), "No response within 1s");
}

#[test]
fn add_times_out_on_a_registry_that_never_answers() {
  let registry = start_hanging_server();
  let context = context();
  context.temp_dir().write("ende.json", "{}\n");

  let start = Instant::now();
  let output = context
    .new_command()
    .args("add --http-timeout=1 jsr:@endetest/add")
    .env("JSR_URL", &registry)
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, &format!("{registry}@endetest/add/meta.json"));
  assert_contains!(text, "No response within 1s");
  assert_not_contains!(text, "was not found");
  assert!(start.elapsed() < Duration::from_secs(30), "{text}");
  assert_eq!(context.temp_dir().read_to_string("ende.json"), "{}\n");
}

#[test]
fn invalid_http_timeout_env_var_is_an_error() {
  let context = context();
  let output = context
    .new_command()
    .args("eval 1")
    .env("ENDE_HTTP_TIMEOUT", "soon")
    .run();
  output.assert_exit_code(1);
  assert_contains!(
    output.combined_output(),
    "ENDE_HTTP_TIMEOUT must be a number of seconds (0 for no timeout), not \"soon\""
  );
}

#[test]
fn add_reports_a_refused_connection() {
  let registry = refused_url();
  let context = context();
  context.temp_dir().write("ende.json", "{}\n");

  let output = context
    .new_command()
    .args("add jsr:@endetest/add")
    .env("JSR_URL", &registry)
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, &format!("{registry}@endetest/add/meta.json"));
  assert_contains!(text, "client error (Connect)");
  assert_not_contains!(text, "was not found");
}

#[test]
fn run_reports_a_refused_connection() {
  let url = format!("{}mod.ts", refused_url());
  let context = context();

  let output = context
    .new_command()
    .args_vec(["run", "--allow-import", &url])
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, &url);
  assert_contains!(text, "client error (Connect)");
}

// (Ende only.) The largest timeout, from the env var or the flag, means "no
// limit" in practice; it never overflows.
#[test]
fn huge_http_timeout_is_accepted() {
  let context = TestContextBuilder::new()
    .use_http_server()
    .use_temp_cwd()
    .build();
  let url = "http://localhost:4545/subdir/auto_print_hello.ts";
  let output = context
    .new_command()
    .args_vec(["run", "--allow-import", url])
    .env("ENDE_HTTP_TIMEOUT", u64::MAX.to_string())
    .run();
  output.assert_exit_code(0);
  assert_contains!(output.combined_output(), "hello!");
  let output = context
    .new_command()
    .args_vec([
      "run",
      "--reload",
      &format!("--http-timeout={}", u64::MAX),
      "--allow-import",
      url,
    ])
    .run();
  output.assert_exit_code(0);
  assert_contains!(output.combined_output(), "hello!");
}

// (Ende only.) Messages about registries and timeouts don't show the user
// name, password or query of a URL.
#[test]
fn errors_do_not_show_url_secrets() {
  let context = context();
  context.temp_dir().write("ende.json", "{}\n");
  let registry = refused_url().replace("http://", "http://user:secret@");
  let output = context
    .new_command()
    .args("add jsr:@endetest/add")
    .env("JSR_URL", &registry)
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  assert_contains!(text, "@endetest/add/meta.json");
  assert_not_contains!(text, "secret");

  let url = format!(
    "{}mod.ts?token=hunter2",
    start_hanging_server().replace("http://", "http://user:secret@")
  );
  let output = context
    .new_command()
    .args_vec(["run", "--http-timeout=1", "--allow-import", &url])
    .run();
  output.assert_exit_code(1);
  let text = output.combined_output();
  let timeout_line = text
    .lines()
    .find(|line| line.contains("No response within"))
    .unwrap_or_else(|| panic!("{text}"));
  assert_not_contains!(timeout_line, "secret");
  assert_not_contains!(timeout_line, "hunter2");
  assert_contains!(timeout_line, "/mod.ts");
}
