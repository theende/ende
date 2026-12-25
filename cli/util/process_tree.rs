// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) Kills every process Ende started, and every process those
//! started, however deep: the second Ctrl-C in `ende task`, and the app that
//! `ende desktop --hmr` replaces.
//!
//! Killing only the processes `ende task` started itself leaves what they
//! started running: a shell's `sleep`, a pipeline, a dev server's workers.
//! Nothing is set up beforehand, so how a task's processes start doesn't
//! change: they stay in Ende's process group (Unix), so the terminal's
//! Ctrl-C still reaches all of them and a task in the foreground still reads
//! the terminal.
//!
//! The processes are found by their parent process id at kill time. On
//! Unix, a process whose parent already exited belongs to init then, and
//! isn't found. On Windows, a process keeps its parent's id after the parent
//! exits, so it is found, but that id can be reused: see `windows`.
//!
//! On Unix, a process that detached into a session of its own (`setsid`, a
//! daemon, Node's `detached: true`) is left running, with everything it
//! started: a terminal's Ctrl-C doesn't reach it either. So are the children
//! of a pty wrapper (`script`, `unbuffer`, node-pty, turbo's TUI), which run
//! in a session of their own: they end when killing the wrapper hangs up
//! their terminal, and one that ignores SIGHUP survives.

/// Kills (SIGKILL on Unix, `TerminateProcess` on Windows) every process this
/// process started, and the ones they started, but not this process.
pub fn kill_descendants() {
  #[cfg(unix)]
  unix::kill_descendants();
  #[cfg(windows)]
  windows::kill_descendants();
}

/// Asks the processes [`kill_descendants`] would kill to end (SIGTERM), so
/// they can save what they must first.
#[cfg(unix)]
pub fn terminate_descendants() {
  unix::terminate_descendants();
}

#[cfg(unix)]
mod unix {
  use std::collections::HashSet;

  use nix::sys::signal::Signal;
  use nix::sys::signal::kill;
  use nix::unistd::Pid;

  pub fn kill_descendants() {
    for process in stop_descendants() {
      let _ = kill(process, Signal::SIGKILL);
    }
  }

  pub fn terminate_descendants() {
    let stopped = stop_descendants();
    // All have the signal before any runs again, so none sees another end
    // and starts it anew.
    for signal in [Signal::SIGTERM, Signal::SIGCONT] {
      for process in &stopped {
        let _ = kill(*process, signal);
      }
    }
  }

  /// Stops (SIGSTOP) every descendant, and returns them.
  fn stop_descendants() -> Vec<Pid> {
    let this = std::process::id() as i32;
    let Some(session) = session_of(this) else {
      return Vec::new();
    };
    // Ende, and the processes stopped below: whose children are this run's.
    let mut confirmed = HashSet::from([this]);
    let mut stopped = Vec::new();
    let mut seen = HashSet::new();
    // Each round finds what was started before the last round's stops took
    // effect; a few rounds are plenty.
    for _ in 0..10 {
      let found = descendants_of(this, session)
        .into_iter()
        .filter(|(pid, _)| seen.insert(*pid))
        .collect::<Vec<_>>();
      if found.is_empty() {
        break;
      }
      // Parents come first, so a parent is confirmed before its children.
      for (pid, parent) in found {
        if !confirmed.contains(&parent) {
          continue;
        }
        let process = Pid::from_raw(pid);
        if kill(process, Signal::SIGSTOP).is_err() {
          continue;
        }
        // The pid may belong to another process since the listing. Once
        // stopped, and with its parent stopped too (or Ende, busy here),
        // nothing can reap it, so the pid stays its own until the kill.
        if parent_of(pid) != Some(parent) || session_of(pid) != Some(session) {
          let _ = kill(process, Signal::SIGCONT);
          continue;
        }
        confirmed.insert(pid);
        stopped.push(process);
      }
    }
    stopped
  }

  /// (pid, parent pid) of each descendant in `session`, parents before
  /// their children. One in another session is left out, with what it
  /// started.
  fn descendants_of(root: i32, session: i32) -> Vec<(i32, i32)> {
    let children_of = child_lister();
    let mut found = Vec::new();
    let mut visited = HashSet::from([root]);
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
      for child in children_of(parent) {
        if visited.insert(child) && session_of(child) == Some(session) {
          found.push((child, parent));
          parents.push(child);
        }
      }
    }
    found
  }

  fn session_of(pid: i32) -> Option<i32> {
    // SAFETY: getsid only reads; a pid that doesn't exist is an error.
    let session = unsafe { libc::getsid(pid) };
    (session >= 0).then_some(session)
  }

  #[cfg(target_os = "macos")]
  fn child_lister() -> impl Fn(i32) -> Vec<i32> {
    |parent| {
      // SAFETY: a null buffer asks how many pids the list may need.
      let needed =
        unsafe { libc::proc_listchildpids(parent, std::ptr::null_mut(), 0) };
      if needed <= 0 {
        return Vec::new();
      }
      // Room for children started since.
      let mut pids = vec![0i32; needed as usize + 32];
      // SAFETY: the buffer is valid for writes of the size given.
      let count = unsafe {
        libc::proc_listchildpids(
          parent,
          pids.as_mut_ptr().cast(),
          (pids.len() * size_of::<i32>()) as i32,
        )
      };
      pids.truncate(count.max(0) as usize);
      pids.retain(|pid| *pid > 0);
      pids
    }
  }

  #[cfg(target_os = "macos")]
  fn parent_of(pid: i32) -> Option<i32> {
    // SAFETY: the struct holds only integers and arrays of them, so all
    // zeroes is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: `info` is valid for writes of `size` bytes.
    let written = unsafe {
      libc::proc_pidinfo(
        pid,
        libc::PROC_PIDTBSDINFO,
        0,
        (&raw mut info).cast(),
        size,
      )
    };
    (written == size).then_some(info.pbi_ppid as i32)
  }

  /// Reads /proc once, for the whole walk.
  #[cfg(target_os = "linux")]
  fn child_lister() -> impl Fn(i32) -> Vec<i32> {
    let mut children = std::collections::HashMap::<i32, Vec<i32>>::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
      let pids = entries.filter_map(|entry| {
        entry.ok()?.file_name().to_str()?.parse::<i32>().ok()
      });
      for pid in pids {
        if let Some(parent) = parent_of(pid) {
          children.entry(parent).or_default().push(pid);
        }
      }
    }
    move |parent| children.get(&parent).cloned().unwrap_or_default()
  }

  /// The fourth field of /proc/<pid>/stat, after the name in parentheses
  /// (which can hold spaces and parentheses).
  #[cfg(target_os = "linux")]
  fn parent_of(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(1)?.parse().ok()
  }

  #[cfg(not(any(target_os = "macos", target_os = "linux")))]
  fn child_lister() -> impl Fn(i32) -> Vec<i32> {
    |_| Vec::new()
  }

  #[cfg(not(any(target_os = "macos", target_os = "linux")))]
  fn parent_of(_pid: i32) -> Option<i32> {
    None
  }
}

#[cfg(windows)]
mod windows {
  use std::collections::HashMap;
  use std::os::windows::io::AsRawHandle;
  use std::os::windows::io::FromRawHandle;
  use std::os::windows::io::OwnedHandle;

  use windows_sys::Win32::Foundation::FILETIME;
  use windows_sys::Win32::Foundation::HANDLE;
  use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
  use windows_sys::Win32::System::Diagnostics::ToolHelp::CreateToolhelp32Snapshot;
  use windows_sys::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W;
  use windows_sys::Win32::System::Diagnostics::ToolHelp::Process32FirstW;
  use windows_sys::Win32::System::Diagnostics::ToolHelp::Process32NextW;
  use windows_sys::Win32::System::Diagnostics::ToolHelp::TH32CS_SNAPPROCESS;
  use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
  use windows_sys::Win32::System::Threading::GetCurrentProcess;
  use windows_sys::Win32::System::Threading::GetProcessTimes;
  use windows_sys::Win32::System::Threading::OpenProcess;
  use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;
  use windows_sys::Win32::System::Threading::PROCESS_TERMINATE;
  use windows_sys::Win32::System::Threading::TerminateProcess;

  struct Entry {
    pid: u32,
    parent: u32,
    exe: String,
  }

  /// Process ids are reused, and a process keeps the id of its parent after
  /// the parent exits, so an unrelated process can name a dead descendant's
  /// id as its parent. A process counts only if it was created no earlier
  /// than the parent it names (and so after Ende started), and before the
  /// snapshot it was listed in: a process created since may hold the id of
  /// one that was listed and has exited. (A real child created then is
  /// found in the next round.) Each one is checked and killed through one
  /// open handle, so its id can't be reused in between.
  ///
  /// Left: a process created after a killed descendant exited, with that
  /// descendant's id, that starts a child of its own before the kill ends.
  pub fn kill_descendants() {
    let this = std::process::id();
    // SAFETY: the current process pseudo-handle is always valid.
    let Some(start) = (unsafe { created(GetCurrentProcess()) }) else {
      return;
    };
    // Every descendant found, alive or not, with when it was created.
    let mut known = HashMap::from([(this, start)]);
    // Without a way to pause them, each round kills what the last round's
    // processes started before they died; a few rounds are plenty.
    for _ in 0..10 {
      let taken = now();
      let processes = snapshot();
      let mut found = Vec::new();
      let mut too_new = false;
      loop {
        let before = found.len();
        for entry in &processes {
          if known.contains_key(&entry.pid) {
            continue;
          }
          let Some(&parent_created) = known.get(&entry.parent) else {
            continue;
          };
          // Ende's own console.
          if entry.parent == this && is_console_host(&entry.exe) {
            continue;
          }
          let Some((process, created)) = open(entry.pid) else {
            continue;
          };
          if created < parent_created {
            continue;
          }
          // `>=`: the clock ticks coarsely, so a process created in the
          // snapshot's tick may be newer than the snapshot.
          if created >= taken {
            too_new = true;
            continue;
          }
          known.insert(entry.pid, created);
          found.push(process);
        }
        if found.len() == before {
          break;
        }
      }
      if found.is_empty() && !too_new {
        break;
      }
      for process in &found {
        // SAFETY: the handle is open, with PROCESS_TERMINATE access.
        unsafe { TerminateProcess(process.as_raw_handle(), 1) };
      }
      if too_new {
        // So the next snapshot is taken in a later tick.
        std::thread::sleep(std::time::Duration::from_millis(20));
      }
    }
  }

  fn is_console_host(exe: &str) -> bool {
    exe.eq_ignore_ascii_case("conhost.exe")
      || exe.eq_ignore_ascii_case("OpenConsole.exe")
  }

  /// The system time, in the units of process creation times.
  fn now() -> u64 {
    let mut time = FILETIME {
      dwLowDateTime: 0,
      dwHighDateTime: 0,
    };
    // SAFETY: the pointer is valid for a write.
    unsafe { GetSystemTimeAsFileTime(&mut time) };
    to_u64(&time)
  }

  fn snapshot() -> Vec<Entry> {
    // SAFETY: valid flags; the process id is ignored for this snapshot.
    let handle = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if handle == INVALID_HANDLE_VALUE {
      return Vec::new();
    }
    // SAFETY: `handle` is a new, open handle that nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(handle) };
    // SAFETY: the struct holds only integers, so all zeroes is valid.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut processes = Vec::new();
    // SAFETY: the snapshot handle is open, and `entry` has its size set.
    let mut more =
      unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
      let exe = &entry.szExeFile;
      let len = exe.iter().position(|c| *c == 0).unwrap_or(exe.len());
      processes.push(Entry {
        pid: entry.th32ProcessID,
        parent: entry.th32ParentProcessID,
        exe: String::from_utf16_lossy(&exe[..len]),
      });
      // SAFETY: as above.
      more =
        unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    processes
  }

  /// The process, open to be killed, and when it was created.
  fn open(pid: u32) -> Option<(OwnedHandle, u64)> {
    // SAFETY: plain Win32 call; a null handle means it failed.
    let handle = unsafe {
      OpenProcess(
        PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
        0,
        pid,
      )
    };
    if handle.is_null() {
      return None;
    }
    // SAFETY: `handle` is a new, open handle that nothing else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    // SAFETY: the handle is open, with query access.
    let created = unsafe { created(process.as_raw_handle()) }?;
    Some((process, created))
  }

  /// When the process was created.
  ///
  /// # Safety
  /// `process` must be an open handle with query access.
  unsafe fn created(process: HANDLE) -> Option<u64> {
    // SAFETY: the struct holds only integers, so all zeroes is valid.
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [creation, exit, kernel, user] = &mut times;
    // SAFETY: the caller passes an open handle; the pointers are valid.
    let ok =
      unsafe { GetProcessTimes(process, creation, exit, kernel, user) } != 0;
    ok.then(|| to_u64(&times[0]))
  }

  /// 100ns units since 1601.
  fn to_u64(time: &FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
  }
}
