// Copyright 2018-2026 the Deno authors. MIT license.

// Most of the tests for this are in deno_task_shell.
// These tests are intended to only test integration.

use test_util as util;
use util::TestContextBuilder;
use util::test;

#[test(flaky)]
fn ende_task_ansi_escape_codes() {
  let context = TestContextBuilder::default().use_temp_cwd().build();
  let temp_dir = context.temp_dir();
  temp_dir.write("ende.json", r#"{
  "tasks": {
    "dev": "echo 'BOOO!!!'",
    "next": "\u001b[3F\u001b[0G- dev\u001b[1E\u001b[2K    echo 'I am your friend.'"
  }
}
"#);

  context
    .new_command()
    .args_vec(["task"])
    .with_pty(|mut console| {
      console.expect("Available tasks:");
      console.expect("- dev");
      console.expect("    echo 'BOOO!!!'");
      console.expect("- next");
      console.expect("    - dev    echo 'I am your friend.'");
    });
}

#[test(flaky)]
fn ende_task_control_chars() {
  let context = TestContextBuilder::default().use_temp_cwd().build();
  let temp_dir = context.temp_dir();
  temp_dir.write(
    "ende.json",
    r#"{
  "tasks": {
    "dev": "echo 'BOOO!!!' && \r    echo hi there is my command",
    "serve": {
      "description": "this is a\tm\rangled description",
      "command": "echo hello"
    }
  }
}
"#,
  );

  context
    .new_command()
    .args_vec(["task"])
    .with_pty(|mut console| {
      console.expect("Available tasks:");
      console.expect("- dev");
      console
        .expect("    echo 'BOOO!!!' && \\r    echo hi there is my command");
      console.expect("- serve");
      console.expect("    // this is a\\tm\\rangled description");
      console.expect("    echo hello");
    });
}

// (Ende only.) A process that ignores Ctrl-C doesn't keep `ende task`
// running: a second Ctrl-C kills it, and both are explained first. The
// signals go to `ende task` alone (a test's pty sends none), which forwards
// the first.
#[cfg(unix)]
#[test]
fn ende_task_second_ctrl_c_kills() {
  use std::io::BufRead;

  use nix::sys::signal::Signal;
  use nix::sys::signal::kill;
  use nix::unistd::Pid;

  let context = TestContextBuilder::default().use_temp_cwd().build();
  let temp_dir = context.temp_dir();
  temp_dir.write(
    "ende.json",
    r#"{ "tasks": { "stubborn": "ende run stubborn.ts" } }"#,
  );
  temp_dir.write(
    "stubborn.ts",
    r#"Ende.addSignalListener("SIGINT", () => console.log("ignored"));
console.log("ready");
setInterval(() => {}, 1000);
"#,
  );

  let mut child = context
    .new_command()
    .args_vec(["task", "stubborn"])
    .spawn_with_piped_output();
  let pid = Pid::from_raw(child.id() as i32);
  let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
  let mut wait_for = |text: &str| {
    for line in lines.by_ref() {
      if line.unwrap() == text {
        return;
      }
    }
    panic!("no {text:?} line");
  };
  wait_for("ready");
  kill(pid, Signal::SIGINT).unwrap();
  // The task forwarded it, and the process ignored it.
  wait_for("ignored");
  // Past the second after which `ende task` says what a second Ctrl-C does.
  std::thread::sleep(std::time::Duration::from_millis(1500));
  kill(pid, Signal::SIGINT).unwrap();
  let output = child
    .wait_with_output_and_timeout(std::time::Duration::from_secs(60))
    .unwrap();
  let stderr = String::from_utf8_lossy(&output.stderr);
  let waiting = stderr
    .find("Waiting for the task to stop. Press Ctrl-C again to kill it.")
    .unwrap_or_else(|| panic!("{stderr}"));
  let killing = stderr
    .find("Killing the task.")
    .unwrap_or_else(|| panic!("{stderr}"));
  assert!(waiting < killing, "{stderr}");
  // 128 + SIGKILL: what the task ran was killed.
  assert_eq!(output.status.code(), Some(137), "{stderr}");
}
