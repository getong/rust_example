//! A deterministic `Clock` for TypeScript programs.
//!
//! `Vm::set_clock` replaces `Date.now()`, `new Date()`,
//! `performance.now()` and timer deadlines with values controlled by the
//! host. This is useful for reproducible tests and simulated time.

use std::{
  sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
  },
  time::{Duration, Instant},
};

use nshs::Clock;

#[derive(Debug, Clone)]
pub struct FakeClock {
  base: Instant,
  start_ms: u64,
  unix_ms: Arc<AtomicU64>,
}

impl FakeClock {
  pub fn new(unix_ms: u64) -> Self {
    Self {
      base: Instant::now(),
      start_ms: unix_ms,
      unix_ms: Arc::new(AtomicU64::new(unix_ms)),
    }
  }

  pub fn handle(&self) -> FakeClockHandle {
    FakeClockHandle(self.unix_ms.clone())
  }

  pub fn advance(&self, millis: u64) {
    self.unix_ms.fetch_add(millis, Ordering::SeqCst);
  }

  fn elapsed(&self) -> Duration {
    let now = self.unix_ms.load(Ordering::SeqCst);
    Duration::from_millis(now.saturating_sub(self.start_ms))
  }
}

#[derive(Debug, Clone)]
pub struct FakeClockHandle(Arc<AtomicU64>);

impl FakeClockHandle {
  pub fn advance(&self, millis: u64) {
    self.0.fetch_add(millis, Ordering::SeqCst);
  }

  pub fn now_ms(&self) -> u64 {
    self.0.load(Ordering::SeqCst)
  }
}

impl Clock for FakeClock {
  fn now(&self) -> Instant {
    self.base + self.elapsed()
  }

  fn unix_ms(&self) -> f64 {
    self.unix_ms.load(Ordering::SeqCst) as f64
  }

  fn performance_now(&self) -> Option<f64> {
    Some(self.elapsed().as_millis() as f64)
  }

  fn local_offset(&self, _unix_ms: f64) -> f64 {
    8.0 * 3_600_000.0
  }

  fn least_delay(&self) -> Duration {
    Duration::from_millis(1)
  }
}
