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

// (Ende only.) The second Ctrl-C kills every process the task started, not
// only the one `ende task` started itself: here a shell's `sleep`s, one in
// the background and one in the foreground, all ignoring Ctrl-C. A process
// that detached into its own session (a daemon) is left alone, as a
// terminal's Ctrl-C wouldn't reach it either.
#[cfg(unix)]
#[test]
fn ende_task_second_ctrl_c_kills_what_the_task_started() {
  use std::time::Duration;
  use std::time::Instant;

  use nix::sys::signal::Signal;
  use nix::sys::signal::kill;
  use nix::unistd::Pid;
  use util::assert_contains;

  /// Kills the `sleep`s however the test ends.
  struct KillOnDrop(Vec<Pid>);
  impl Drop for KillOnDrop {
    fn drop(&mut self) {
      for pid in &self.0 {
        let _ = kill(*pid, Signal::SIGKILL);
      }
    }
  }

  /// Running, and not a zombie waiting for its new parent to reap it.
  fn is_running(pid: Pid) -> bool {
    let output = std::process::Command::new("ps")
      .args(["-o", "stat=", "-p", &pid.to_string()])
      .output()
      .unwrap();
    let stat = String::from_utf8_lossy(&output.stdout);
    let stat = stat.trim();
    !stat.is_empty() && !stat.starts_with('Z')
  }

  let context = TestContextBuilder::default().use_temp_cwd().build();
  let temp_dir = context.temp_dir();
  temp_dir.write("ende.json", r#"{ "tasks": { "tree": "sh ./tree.sh" } }"#);
  temp_dir.write(
    "tree.sh",
    r#"trap '' INT
perl -MPOSIX -e 'defined(POSIX::setsid()) or die; open(my $f, ">", "detached.tmp") or die; print $f "$$\n"; close($f); rename("detached.tmp", "detached.pid") or die; exec @ARGV' sleep 32 &
sleep 30 &
echo $! > bg.pid
sh -c 'echo $$ > fg.tmp; mv fg.tmp fg.pid; exec sleep 31'
"#,
  );

  // Not a pipe: a `sleep` that survives would keep it open.
  let stderr_path = temp_dir.path().join("stderr.txt");
  let mut child = context
    .new_command()
    .args_vec(["task", "tree"])
    .stdout(std::process::Stdio::null())
    .stderr(std::fs::File::create(&stderr_path).unwrap())
    .spawn()
    .unwrap();
  let pid = Pid::from_raw(child.id() as i32);
  let read_pid = |name: &str| {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
      let text =
        std::fs::read_to_string(temp_dir.path().join(name)).unwrap_or_default();
      if let Ok(pid) = text.trim().parse::<i32>() {
        return Pid::from_raw(pid);
      }
      assert!(Instant::now() < deadline, "no {name}");
      std::thread::sleep(Duration::from_millis(20));
    }
  };
  let detached = read_pid("detached.pid");
  let sleeps = [read_pid("bg.pid"), read_pid("fg.pid")];
  let _guard = KillOnDrop(vec![detached, sleeps[0], sleeps[1]]);

  kill(pid, Signal::SIGINT).unwrap();
  std::thread::sleep(Duration::from_millis(300));
  kill(pid, Signal::SIGINT).unwrap();
  let deadline = Instant::now() + Duration::from_secs(30);
  let status = loop {
    if let Some(status) = child.try_wait().unwrap() {
      break status;
    }
    if Instant::now() > deadline {
      let _ = child.kill();
      panic!("ende task didn't exit");
    }
    std::thread::sleep(Duration::from_millis(20));
  };
  let stderr = std::fs::read_to_string(&stderr_path).unwrap();
  assert_contains!(stderr, "Killing the task.");

  let deadline = Instant::now() + Duration::from_secs(5);
  let mut alive = sleeps.to_vec();
  while !alive.is_empty() && Instant::now() < deadline {
    alive.retain(|pid| is_running(*pid));
    std::thread::sleep(Duration::from_millis(20));
  }
  assert!(alive.is_empty(), "still running: {alive:?} of {sleeps:?}");
  assert!(is_running(detached), "the detached sleep was killed");
  // 128 + SIGKILL: what the task ran was killed.
  assert_eq!(status.code(), Some(137), "{stderr}");
}
