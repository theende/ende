// Copyright 2018-2026 the Deno authors. MIT license.

use std::cell::OnceCell;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::env;
use std::rc::Rc;
use std::rc::Weak;
use std::sync::Arc;

use async_trait::async_trait;
use ende_core::futures;
use ende_core::futures::FutureExt;
use ende_core::unsync::JoinHandle;
use ende_core::unsync::spawn;
use tokio::sync::OwnedSemaphorePermit;
use tokio::sync::Semaphore;
use tokio::sync::mpsc;
use tokio::sync::mpsc::WeakSender;

use crate::CronError;
use crate::CronHandle;
use crate::CronHandler;
use crate::CronNextResult;
use crate::CronSpec;
use crate::cron::Schedule;

const MAX_CRONS: usize = 100;
const DISPATCH_CONCURRENCY_LIMIT: usize = 50;
const MAX_BACKOFF_MS: u32 = 60 * 60 * 1_000; // 1 hour
const MAX_BACKOFF_COUNT: usize = 5;
const DEFAULT_BACKOFF_SCHEDULE: [u32; 5] = [100, 1_000, 5_000, 30_000, 60_000];

pub struct LocalCronHandler {
  cron_schedule_tx: OnceCell<mpsc::Sender<(String, bool)>>,
  concurrency_limiter: Arc<Semaphore>,
  cron_loop_join_handle: OnceCell<JoinHandle<()>>,
  runtime_state: Rc<RefCell<RuntimeState>>,
}

struct RuntimeState {
  crons: HashMap<String, Cron>,
  scheduled_deadlines: BTreeMap<u64, Vec<String>>,
}

struct Cron {
  spec: CronSpec,
  // The entry owns the channel: removing it ends the handle's `next()`.
  next_tx: mpsc::Sender<()>,
  current_execution_retries: u32,
}

impl Cron {
  fn backoff_schedule(&self) -> &[u32] {
    self
      .spec
      .backoff_schedule
      .as_deref()
      .unwrap_or(&DEFAULT_BACKOFF_SCHEDULE)
  }
}

impl Default for LocalCronHandler {
  fn default() -> Self {
    Self::new()
  }
}

impl LocalCronHandler {
  pub fn new() -> Self {
    Self {
      cron_schedule_tx: OnceCell::new(),
      concurrency_limiter: Arc::new(Semaphore::new(DISPATCH_CONCURRENCY_LIMIT)),
      cron_loop_join_handle: OnceCell::new(),
      runtime_state: Rc::new(RefCell::new(RuntimeState {
        crons: HashMap::new(),
        scheduled_deadlines: BTreeMap::new(),
      })),
    }
  }

  async fn cron_loop(
    runtime_state: Rc<RefCell<RuntimeState>>,
    mut cron_schedule_rx: mpsc::Receiver<(String, bool)>,
  ) -> Result<(), CronError> {
    loop {
      let earliest_deadline = runtime_state
        .borrow()
        .scheduled_deadlines
        .keys()
        .next()
        .copied();

      let sleep_fut = if let Some(earliest_deadline) = earliest_deadline {
        let now = chrono::Utc::now().timestamp_millis() as u64;
        if let Some(delta) = earliest_deadline.checked_sub(now) {
          tokio::time::sleep(std::time::Duration::from_millis(delta)).boxed()
        } else {
          std::future::ready(()).boxed()
        }
      } else {
        futures::future::pending().boxed()
      };

      let cron_to_schedule = tokio::select! {
        _ = sleep_fut => None,
        x = cron_schedule_rx.recv() => {
          if x.is_none() {
            return Ok(());
          };
          x
        }
      };

      // Schedule next execution of the cron if needed.
      if let Some((name, prev_success)) = cron_to_schedule {
        let mut runtime_state = runtime_state.borrow_mut();
        if let Some(cron) = runtime_state.crons.get_mut(&name) {
          let backoff_schedule = cron.backoff_schedule();
          let next_deadline = if !prev_success
            && cron.current_execution_retries < backoff_schedule.len() as u32
          {
            let backoff_ms =
              backoff_schedule[cron.current_execution_retries as usize];
            let now = chrono::Utc::now().timestamp_millis() as u64;
            cron.current_execution_retries += 1;
            Some(now + backoff_ms as u64)
          } else {
            match compute_next_deadline(&cron.spec.cron_schedule) {
              Ok(next_ts) => {
                cron.current_execution_retries = 0;
                Some(next_ts)
              }
              Err(err) => {
                #[allow(
                  clippy::print_stderr,
                  reason = "no logger in this crate"
                )]
                {
                  eprintln!(
                    "error: dropping cron '{name}': cannot compute its next run: {err}"
                  );
                }
                None
              }
            }
          };
          match next_deadline {
            Some(next_deadline) => runtime_state
              .scheduled_deadlines
              .entry(next_deadline)
              .or_default()
              .push(name.to_string()),
            None => {
              runtime_state.crons.remove(&name);
            }
          }
        }
      }

      // Dispatch ready to execute crons.
      let crons_to_execute = {
        let mut runtime_state = runtime_state.borrow_mut();
        runtime_state.get_ready_crons()?
      };
      for (_, tx) in crons_to_execute {
        let _ = tx.send(()).await;
      }
    }
  }
}

impl RuntimeState {
  /// Removes the cron registered under `name` only if it is the one that
  /// `owner` was created for. A stale handle must not remove a newer cron that
  /// reused the name.
  fn remove_cron_owned_by(&mut self, name: &str, owner: &WeakSender<()>) {
    let owned = owner.upgrade().is_some_and(|tx| {
      self
        .crons
        .get(name)
        .is_some_and(|c| c.next_tx.same_channel(&tx))
    });
    if owned {
      self.crons.remove(name);
    }
  }

  fn get_ready_crons(
    &mut self,
  ) -> Result<Vec<(String, mpsc::Sender<()>)>, CronError> {
    let now = chrono::Utc::now().timestamp_millis() as u64;

    let ready = {
      let to_remove = self
        .scheduled_deadlines
        .range(..=now)
        .map(|(ts, _)| *ts)
        .collect::<Vec<_>>();
      to_remove
        .iter()
        .flat_map(|ts| {
          self
            .scheduled_deadlines
            .remove(ts)
            .unwrap()
            .iter()
            .map(move |name| (*ts, name.clone()))
            .collect::<Vec<_>>()
        })
        .filter_map(|(_, name)| {
          self
            .crons
            .get(&name)
            .map(|c| (name.clone(), c.next_tx.clone()))
        })
        .collect::<Vec<_>>()
    };

    Ok(ready)
  }
}

impl CronHandler for LocalCronHandler {
  fn create(&self, spec: CronSpec) -> Result<Rc<dyn CronHandle>, CronError> {
    // Ensure that the cron loop is started.
    self.cron_loop_join_handle.get_or_init(|| {
      let (cron_schedule_tx, cron_schedule_rx) =
        mpsc::channel::<(String, bool)>(1);
      self.cron_schedule_tx.set(cron_schedule_tx).unwrap();
      let runtime_state = self.runtime_state.clone();
      spawn(async move {
        if let Err(err) =
          LocalCronHandler::cron_loop(runtime_state, cron_schedule_rx).await
        {
          #[allow(clippy::print_stderr, reason = "no logger in this crate")]
          {
            eprintln!("error: cron loop stopped: {err}");
          }
        }
      })
    });

    let mut runtime_state = self.runtime_state.borrow_mut();

    if runtime_state.crons.len() >= MAX_CRONS {
      return Err(CronError::TooManyCrons);
    }
    if runtime_state.crons.contains_key(&spec.name) {
      return Err(CronError::AlreadyExists);
    }

    // Validate schedule expression.
    let schedule = spec
      .cron_schedule
      .parse::<Schedule>()
      .map_err(|_| CronError::InvalidCron)?;
    // A schedule such as "0 0 31 FEB *" parses but never fires.
    if schedule.next_after(chrono::Utc::now()).is_none() {
      return Err(CronError::InvalidCron);
    }

    // Validate backoff_schedule.
    if let Some(backoff_schedule) = &spec.backoff_schedule {
      validate_backoff_schedule(backoff_schedule)?;
    }

    let (next_tx, next_rx) = mpsc::channel::<()>(1);
    let cron = Cron {
      spec: spec.clone(),
      next_tx: next_tx.clone(),
      current_execution_retries: 0,
    };
    runtime_state.crons.insert(spec.name.clone(), cron);

    Ok(Rc::new(CronExecutionHandle {
      name: spec.name.clone(),
      cron_schedule_tx: self.cron_schedule_tx.get().unwrap().clone(),
      concurrency_limiter: self.concurrency_limiter.clone(),
      runtime_state: Rc::downgrade(&self.runtime_state),
      inner: RefCell::new(Inner {
        next_rx: Some(next_rx),
        next_tx: next_tx.downgrade(),
        permit: None,
      }),
    }))
  }
}

impl Drop for LocalCronHandler {
  fn drop(&mut self) {
    if let Some(handle) = self.cron_loop_join_handle.take() {
      handle.abort();
    }
  }
}

pub struct CronExecutionHandle {
  name: String,
  runtime_state: Weak<RefCell<RuntimeState>>,
  cron_schedule_tx: mpsc::Sender<(String, bool)>,
  concurrency_limiter: Arc<Semaphore>,
  inner: RefCell<Inner>,
}

struct Inner {
  next_rx: Option<mpsc::Receiver<()>>,
  next_tx: mpsc::WeakSender<()>,
  permit: Option<OwnedSemaphorePermit>,
}

#[async_trait(?Send)]
impl CronHandle for CronExecutionHandle {
  async fn next(
    &self,
    prev_success: bool,
  ) -> Result<CronNextResult, CronError> {
    self.inner.borrow_mut().permit.take();

    if self
      .cron_schedule_tx
      .send((self.name.clone(), prev_success))
      .await
      .is_err()
    {
      return Ok(CronNextResult {
        active: false,
        traceparent: None,
      });
    };

    let Some(mut next_rx) = self.inner.borrow_mut().next_rx.take() else {
      return Ok(CronNextResult {
        active: false,
        traceparent: None,
      });
    };
    if next_rx.recv().await.is_none() {
      return Ok(CronNextResult {
        active: false,
        traceparent: None,
      });
    };

    let permit = self.concurrency_limiter.clone().acquire_owned().await?;
    let mut inner = self.inner.borrow_mut();
    inner.next_rx = Some(next_rx);
    inner.permit = Some(permit);
    Ok(CronNextResult {
      active: true,
      traceparent: None,
    })
  }

  fn close(&self) {
    let next_tx = self.inner.borrow().next_tx.clone();
    if let Some(runtime_state) = self.runtime_state.upgrade() {
      runtime_state
        .borrow_mut()
        .remove_cron_owned_by(&self.name, &next_tx);
    }
  }
}

fn compute_next_deadline(cron_expression: &str) -> Result<u64, CronError> {
  let now = chrono::Utc::now();

  if let Ok(test_schedule) = env::var("ENDE_CRON_TEST_SCHEDULE_OFFSET")
    && let Ok(offset) = test_schedule.parse::<u64>()
  {
    return Ok(now.timestamp_millis() as u64 + offset);
  }

  let cron = cron_expression
    .parse::<Schedule>()
    .map_err(|_| CronError::InvalidCron)?;
  let Some(next_deadline) = cron.next_after(now) else {
    return Err(CronError::InvalidCron);
  };
  Ok(next_deadline.timestamp_millis() as u64)
}

fn validate_backoff_schedule(
  backoff_schedule: &[u32],
) -> Result<(), CronError> {
  if backoff_schedule.len() > MAX_BACKOFF_COUNT {
    return Err(CronError::InvalidBackoff);
  }
  if backoff_schedule.iter().any(|s| *s > MAX_BACKOFF_MS) {
    return Err(CronError::InvalidBackoff);
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_compute_next_deadline() {
    let now = chrono::Utc::now().timestamp_millis() as u64;
    assert!(compute_next_deadline("*/1 * * * *").unwrap() > now);
    assert!(compute_next_deadline("* * * * *").unwrap() > now);
    assert!(compute_next_deadline("bogus").is_err());
    assert!(compute_next_deadline("* * * * * *").is_err());
    assert!(compute_next_deadline("* * *").is_err());
  }

  fn cron(name: &str) -> (Cron, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel::<()>(1);
    let spec = CronSpec {
      name: name.to_string(),
      cron_schedule: "* * * * *".to_string(),
      backoff_schedule: None,
    };
    let cron = Cron {
      spec,
      next_tx: tx,
      current_execution_retries: 0,
    };
    (cron, rx)
  }

  #[test]
  fn stale_handle_cannot_remove_newer_cron() {
    let mut state = RuntimeState {
      crons: HashMap::new(),
      scheduled_deadlines: BTreeMap::new(),
    };
    let (old, mut old_rx) = cron("a");
    let old_handle_tx = old.next_tx.downgrade();
    state.crons.insert("a".to_string(), old);

    // The loop drops the job: the old handle's receiver ends.
    state.crons.remove("a");
    assert!(matches!(
      old_rx.try_recv(),
      Err(mpsc::error::TryRecvError::Disconnected)
    ));
    assert!(old_handle_tx.upgrade().is_none());

    let (newer, _newer_rx) = cron("a");
    state.crons.insert("a".to_string(), newer);
    state.remove_cron_owned_by("a", &old_handle_tx);
    assert!(state.crons.contains_key("a"));
  }

  #[test]
  fn handle_removes_its_own_cron() {
    let mut state = RuntimeState {
      crons: HashMap::new(),
      scheduled_deadlines: BTreeMap::new(),
    };
    let (c, _rx) = cron("a");
    let owner = c.next_tx.downgrade();
    state.crons.insert("a".to_string(), c);
    state.remove_cron_owned_by("a", &owner);
    assert!(!state.crons.contains_key("a"));
  }
}
