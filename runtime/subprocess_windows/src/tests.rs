// Copyright 2018-2026 the Deno authors. MIT license.

use std::ffi::OsStr;
use std::io;

use crate::Command;

#[test]
fn spawn_rejects_nuls_in_arguments() {
  for verbatim_arguments in [false, true] {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
      .arg(OsStr::new("invalid\0argument"))
      .arg("must-not-be-dropped")
      .verbatim_arguments(verbatim_arguments);

    let error = command.spawn().err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(error.to_string(), "nul byte found in provided data");
  }
}

/// The handle count is process-wide, so the leak tests must not overlap.
static LEAK_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

const ATTEMPTS: u32 = 200;

fn process_handle_count() -> u32 {
  use windows_sys::Win32::System::Threading::GetCurrentProcess;
  use windows_sys::Win32::System::Threading::GetProcessHandleCount;

  let mut count = 0;
  // SAFETY: the pseudo handle is always valid and `count` outlives the call.
  let ok = unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
  assert_ne!(ok, 0);
  count
}

/// A file that exists but is not a valid executable: the program is found,
/// the stdio handles are duplicated, and then CreateProcessW fails.
#[allow(
  clippy::disallowed_methods,
  reason = "the test needs a real file on disk"
)]
fn junk_exe(name: &str) -> std::path::PathBuf {
  let path = std::env::temp_dir()
    .join(format!("ende_{name}_{}.exe", std::process::id()));
  std::fs::write(&path, b"this is not a PE file").unwrap();
  path
}

/// Runs `attempt` many times and asserts that it does not leak handles. A
/// leak of even one handle per attempt grows the count by `ATTEMPTS`, which is
/// well above the allowed slack.
fn assert_no_handle_leak(mut attempt: impl FnMut()) {
  let _guard = LEAK_TESTS.lock().unwrap_or_else(|e| e.into_inner());
  attempt(); // warm up any lazily created handles
  let before = process_handle_count();
  for _ in 0..ATTEMPTS {
    attempt();
  }
  let after = process_handle_count();
  assert!(
    after < before + ATTEMPTS / 2,
    "handle count grew from {before} to {after}"
  );
}

/// A new raw handle to the file at `path`, owned by the caller.
#[allow(
  clippy::disallowed_methods,
  reason = "the test needs a real file on disk"
)]
fn raw_handle(path: &std::path::Path) -> std::os::windows::raw::HANDLE {
  use std::os::windows::io::IntoRawHandle;
  std::fs::File::open(path).unwrap().into_raw_handle()
}

#[test]
#[allow(
  clippy::disallowed_methods,
  reason = "the test needs a real file on disk"
)]
fn failed_spawn_does_not_leak_handles() {
  use crate::Stdio;

  let program = junk_exe("not_an_exe");
  assert_no_handle_leak(|| {
    let mut command = Command::new(&program);
    command
      .stdin(Stdio::Null)
      .stdout(Stdio::Null)
      .stderr(Stdio::Null);
    assert!(command.spawn().is_err());
  });
  std::fs::remove_file(&program).unwrap();
}

#[test]
#[allow(
  clippy::disallowed_methods,
  reason = "the test needs a real file on disk"
)]
fn failed_spawn_consumes_pipe_raw_and_extra_handles() {
  use crate::Stdio;

  let program = junk_exe("not_an_exe_pipes");
  assert_no_handle_leak(|| {
    let mut command = Command::new(&program);
    command
      .stdin(Stdio::Pipe)
      .stdout(Stdio::RawHandle(raw_handle(&program)))
      .stderr(Stdio::RawHandle(raw_handle(&program)))
      .extra_handle(Some(raw_handle(&program)));
    assert!(command.spawn().is_err());
    // The handles were consumed, so a second spawn cannot close them again.
    assert!(matches!(command.stdout, Stdio::Null));
    assert!(matches!(command.stderr, Stdio::Null));
    assert!(command.extra_handles.iter().all(Option::is_none));
  });
  std::fs::remove_file(&program).unwrap();
}

#[test]
#[allow(
  clippy::disallowed_methods,
  reason = "the test needs a real file on disk"
)]
fn failed_stdio_create_closes_every_raw_handle() {
  use crate::env::CommandEnv;
  use crate::process::SpawnOptions;
  use crate::process_stdio::StdioContainer;
  use crate::process_stdio::uv_stdio_create;

  let path = junk_exe("stdio_create");
  let env = CommandEnv::default();
  assert_no_handle_leak(|| {
    // The null handle in the middle makes the creation fail after the first
    // slot was processed and before the last one was.
    let options = SpawnOptions {
      flags: 0,
      file: path.as_os_str().into(),
      args: vec![path.as_os_str().into()],
      env: &env,
      cwd: None,
      stdio: vec![
        StdioContainer::RawHandle(raw_handle(&path)),
        StdioContainer::RawHandle(std::ptr::null_mut()),
        StdioContainer::RawHandle(raw_handle(&path)),
      ],
    };
    assert!(uv_stdio_create(&options).is_err());
  });
  std::fs::remove_file(&path).unwrap();
}

#[test]
#[allow(
  clippy::disallowed_methods,
  reason = "the test needs a real file on disk"
)]
fn dropping_an_unspawned_command_closes_its_handles() {
  use crate::Stdio;

  let path = junk_exe("never_spawned");
  assert_no_handle_leak(|| {
    let mut command = Command::new(&path);
    command
      .stdin(Stdio::RawHandle(raw_handle(&path)))
      .stdout(Stdio::RawHandle(raw_handle(&path)))
      .extra_handle(Some(raw_handle(&path)));
    // Replacing a raw slot closes the handle it held.
    command.stderr(Stdio::RawHandle(raw_handle(&path)));
    command.stderr(Stdio::Null);
    drop(command);
  });
  std::fs::remove_file(&path).unwrap();
}
