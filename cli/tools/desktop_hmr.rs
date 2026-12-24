// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) The parent's side of `ende desktop --hmr`: hears from the
//! running app that code it loaded has changed, rebuilds, and replaces the
//! app. The app's side is cli/rt/hmr.rs, which knows what V8 has loaded.

use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::process::ExitStatus;
use std::time::Duration;

use deno_terminal::colors;
use ende_core::anyhow::Context;
use ende_core::error::AnyError;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use uuid::Uuid;

/// How long a connection may take to send the token.
const READ_TIMEOUT: Duration = Duration::from_secs(1);

/// Where the app asks for a restart: it connects to `addr` and sends `token`,
/// nothing else.
pub struct RestartEndpoint {
  pub addr: SocketAddr,
  pub token: String,
}

/// Listens on a loopback port for the app's restart requests, for as long as
/// the tokio runtime runs. Each one is put in `requests`, whose capacity of
/// one is what makes the requests sent during a build into a single one.
///
/// Every process on the machine can connect, so a request counts only with
/// the token, which is random and which only the app is given.
pub async fn listen_for_restarts(
  requests: mpsc::Sender<()>,
) -> Result<RestartEndpoint, AnyError> {
  let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
    .await
    .context("failed to listen for the desktop app's restart requests")?;
  let endpoint = RestartEndpoint {
    addr: listener.local_addr()?,
    token: Uuid::new_v4().simple().to_string(),
  };
  let token = endpoint.token.clone();
  tokio::spawn(async move {
    loop {
      match listener.accept().await {
        Ok((stream, _)) => {
          let token = token.clone();
          let requests = requests.clone();
          // On its own task, so a silent connection doesn't hold up the app's.
          tokio::spawn(async move {
            if sends_token(stream, &token).await {
              // Full: a request is already waiting, and this one joins it.
              let _ = requests.try_send(());
            }
          });
        }
        Err(err) => {
          log::debug!("[desktop] accepting a restart request failed: {err}");
          tokio::time::sleep(Duration::from_millis(200)).await;
        }
      }
    }
  });
  Ok(endpoint)
}

/// Whether `stream` sends `token`. Reads no more than that, and gives up
/// after [`READ_TIMEOUT`].
async fn sends_token(mut stream: TcpStream, token: &str) -> bool {
  let mut received = vec![0; token.len()];
  let read =
    tokio::time::timeout(READ_TIMEOUT, stream.read_exact(&mut received)).await;
  matches!(read, Ok(Ok(_))) && received == token.as_bytes()
}

/// The running app, as [`run_app`] needs it.
pub trait App {
  /// Waits for the app to exit by itself. Called again after a call was
  /// dropped, so it must not lose the status.
  async fn wait(&mut self) -> Result<ExitStatus, AnyError>;
  /// Ends the app, and returns when it's gone.
  async fn stop(self) -> Result<(), AnyError>;
}

/// Runs the app until it exits by itself, and returns its status. On each of
/// `restarts`, builds the app anew while the old one keeps running, then
/// stops the old one, and installs and launches the new one. A failed build
/// is printed, and the old app stays.
pub async fn run_app<A: App>(
  mut restarts: mpsc::Receiver<()>,
  mut launch: impl FnMut() -> Result<A, AnyError>,
  mut build: impl AsyncFnMut() -> Result<(), AnyError>,
  mut install: impl FnMut() -> Result<(), AnyError>,
) -> Result<ExitStatus, AnyError> {
  let mut app = launch()?;
  let mut built_again = false;
  loop {
    tokio::select! {
      biased;
      status = app.wait() => return status,
      Some(()) = restarts.recv() => {}
    }
    let built = tokio::select! {
      biased;
      status = app.wait() => return status,
      built = build() => built,
    };
    if let Err(err) = built {
      log::error!(
        "{}: {}\nThe app keeps running its old code.",
        colors::red_bold("error"),
        format!("{err:?}").trim_start_matches("error: ")
      );
      built_again = false;
      continue;
    }
    // A build hardly ever yields, so the select above may not have seen that
    // the app exited meanwhile.
    tokio::select! {
      biased;
      status = app.wait() => return status,
      () = tokio::task::yield_now() => {}
    }
    if !built_again && !restarts.is_empty() {
      // A file changed during the build, which may have read it before that.
      // Build again rather than launch an app that's already out of date. But
      // only once: files that change all the time mustn't put off the launch.
      built_again = true;
      continue;
    }
    built_again = false;
    // Before the install: Windows locks the library of a running app.
    app.stop().await?;
    // From the old app. The new one asks itself if its code is out of date.
    let _ = restarts.try_recv();
    install()?;
    app = launch()?;
  }
}

#[cfg(test)]
mod tests {
  use std::cell::RefCell;
  use std::rc::Rc;

  use ende_core::anyhow::bail;
  use tokio::io::AsyncWriteExt;
  use tokio::sync::oneshot;

  use super::*;

  async fn send(addr: SocketAddr, bytes: &[u8]) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(bytes).await.unwrap();
    // Until the listener has read what it wants and hung up.
    let _ = stream.shutdown().await;
    let _ = stream.read(&mut [0; 1]).await;
  }

  #[tokio::test]
  async fn restart_request_needs_the_token() {
    let (tx, mut rx) = mpsc::channel(1);
    let endpoint = listen_for_restarts(tx).await.unwrap();
    assert!(endpoint.addr.ip().is_loopback());
    assert_eq!(endpoint.token.len(), 32);

    send(endpoint.addr, b"").await;
    send(endpoint.addr, b"restart").await;
    send(endpoint.addr, "0".repeat(32).as_bytes()).await;
    send(endpoint.addr, &endpoint.token.as_bytes()[..31]).await;
    assert!(rx.try_recv().is_err());

    send(endpoint.addr, endpoint.token.as_bytes()).await;
    assert_eq!(rx.recv().await, Some(()));
  }

  #[tokio::test]
  async fn silent_connection_does_not_block_a_request() {
    let (tx, mut rx) = mpsc::channel(1);
    let endpoint = listen_for_restarts(tx).await.unwrap();
    let _silent = TcpStream::connect(endpoint.addr).await.unwrap();
    send(endpoint.addr, endpoint.token.as_bytes()).await;
    assert_eq!(rx.recv().await, Some(()));
  }

  #[tokio::test]
  async fn restart_requests_are_coalesced() {
    let (tx, mut rx) = mpsc::channel(1);
    let endpoint = listen_for_restarts(tx).await.unwrap();
    for _ in 0..3 {
      send(endpoint.addr, endpoint.token.as_bytes()).await;
    }
    assert_eq!(rx.recv().await, Some(()));
    assert!(rx.try_recv().is_err());
  }

  /// What the loop did, in order, and the exits of the launched apps.
  #[derive(Default)]
  struct Log {
    events: RefCell<Vec<&'static str>>,
    exits: RefCell<Vec<oneshot::Sender<ExitStatus>>>,
  }

  impl Log {
    fn add(&self, event: &'static str) {
      self.events.borrow_mut().push(event);
    }

    /// Ends the app launched last.
    fn exit_app(&self, code: i32) {
      let exit = self.exits.borrow_mut().pop().unwrap();
      exit.send(exit_status(code)).unwrap();
    }
  }

  fn exit_status(code: i32) -> ExitStatus {
    #[cfg(unix)]
    return std::os::unix::process::ExitStatusExt::from_raw(code << 8);
    #[cfg(windows)]
    return std::os::windows::process::ExitStatusExt::from_raw(code as u32);
  }

  struct FakeApp {
    log: Rc<Log>,
    exit: oneshot::Receiver<ExitStatus>,
  }

  impl App for FakeApp {
    async fn wait(&mut self) -> Result<ExitStatus, AnyError> {
      Ok((&mut self.exit).await?)
    }

    async fn stop(self) -> Result<(), AnyError> {
      self.log.add("stop");
      Ok(())
    }
  }

  /// Runs the loop with `build`, which gets the number of the build, from 1.
  async fn run(
    log: &Rc<Log>,
    restarts: mpsc::Receiver<()>,
    mut build: impl AsyncFnMut(usize) -> Result<(), AnyError>,
  ) -> Result<ExitStatus, AnyError> {
    let mut builds = 0;
    let running = run_app(
      restarts,
      || {
        log.add("launch");
        let (tx, exit) = oneshot::channel();
        log.exits.borrow_mut().push(tx);
        Ok(FakeApp {
          log: log.clone(),
          exit,
        })
      },
      async || {
        log.add("build");
        builds += 1;
        build(builds).await
      },
      || {
        log.add("install");
        Ok(())
      },
    );
    tokio::time::timeout(Duration::from_secs(10), running)
      .await
      .expect("the loop hangs")
  }

  /// Lets the loop run until it waits for something.
  async fn settle() {
    for _ in 0..20 {
      tokio::task::yield_now().await;
    }
  }

  #[tokio::test]
  async fn restart_builds_before_it_stops_the_app() {
    let log = Rc::new(Log::default());
    let (tx, rx) = mpsc::channel(1);
    let (status, ()) = tokio::join!(run(&log, rx, async |_| Ok(())), async {
      tx.try_send(()).unwrap();
      settle().await;
      log.exit_app(0);
    });
    assert!(status.unwrap().success());
    assert_eq!(
      *log.events.borrow(),
      ["launch", "build", "stop", "install", "launch"]
    );
  }

  #[tokio::test]
  async fn failed_build_keeps_the_app() {
    let log = Rc::new(Log::default());
    let (tx, rx) = mpsc::channel(1);
    let (status, ()) =
      tokio::join!(run(&log, rx, async |_| bail!("syntax error")), async {
        tx.try_send(()).unwrap();
        settle().await;
        assert_eq!(*log.events.borrow(), ["launch", "build"]);
        // The app that never stopped still decides the status.
        log.exit_app(3);
      });
    assert_eq!(status.unwrap().code(), Some(3));
    assert_eq!(*log.events.borrow(), ["launch", "build"]);
  }

  #[tokio::test]
  async fn changes_during_a_build_cause_one_more_build() {
    let log = Rc::new(Log::default());
    let (tx, rx) = mpsc::channel(1);
    let changes = tx.clone();
    let build = async move |number| {
      if number == 1 {
        for _ in 0..3 {
          let _ = changes.try_send(());
        }
      }
      Ok(())
    };
    let (status, ()) = tokio::join!(run(&log, rx, build), async {
      tx.try_send(()).unwrap();
      settle().await;
      log.exit_app(0);
    });
    assert!(status.unwrap().success());
    // The first build's app is out of date, so it's never launched.
    assert_eq!(
      *log.events.borrow(),
      ["launch", "build", "build", "stop", "install", "launch"]
    );
  }

  #[tokio::test]
  async fn changes_during_every_build_do_not_put_off_the_launch() {
    let log = Rc::new(Log::default());
    let (tx, rx) = mpsc::channel(1);
    let changes = tx.clone();
    let build = async move |_| {
      let _ = changes.try_send(());
      Ok(())
    };
    let (status, ()) = tokio::join!(run(&log, rx, build), async {
      tx.try_send(()).unwrap();
      settle().await;
      log.exit_app(0);
    });
    assert!(status.unwrap().success());
    assert_eq!(
      *log.events.borrow(),
      ["launch", "build", "build", "stop", "install", "launch"]
    );
  }

  #[tokio::test]
  async fn app_that_exits_ends_the_run_with_its_status() {
    let log = Rc::new(Log::default());
    // As in a run with `--inspect` and no `--hmr`: nobody asks for restarts.
    let (_, rx) = mpsc::channel(1);
    let (status, ()) = tokio::join!(run(&log, rx, async |_| Ok(())), async {
      settle().await;
      log.exit_app(7);
    });
    assert_eq!(status.unwrap().code(), Some(7));
    assert_eq!(*log.events.borrow(), ["launch"]);
  }

  #[tokio::test]
  async fn app_that_exits_during_a_build_ends_the_run() {
    let log = Rc::new(Log::default());
    let (tx, rx) = mpsc::channel(1);
    let (status, ()) = tokio::join!(
      run(&log, rx, async |_| std::future::pending().await),
      async {
        tx.try_send(()).unwrap();
        settle().await;
        log.exit_app(7);
      }
    );
    assert_eq!(status.unwrap().code(), Some(7));
    assert_eq!(*log.events.borrow(), ["launch", "build"]);
  }

  #[tokio::test]
  async fn app_that_exits_during_a_build_that_never_yields_ends_the_run() {
    let log = Rc::new(Log::default());
    let (tx, rx) = mpsc::channel(1);
    tx.try_send(()).unwrap();
    let status = run(&log, rx, async |_| {
      log.exit_app(7);
      Ok(())
    })
    .await;
    assert_eq!(status.unwrap().code(), Some(7));
    assert_eq!(*log.events.borrow(), ["launch", "build"]);
  }
}
