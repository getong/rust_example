//! Hot-reloadable runtime configuration.
//!
//! Non-critical tunables (announce cadence, membership-guard timeout) live
//! in a process-wide `ArcSwap` so they can be changed at runtime via
//! `GET/POST /config` without a restart. Critical settings (raft timeouts,
//! listen addresses, group layout) intentionally stay CLI-only: changing
//! them safely requires a coordinated restart.
//!
//! Consumers load the current value at each use site (guard tick, announce
//! round), so an update takes effect on the next cycle — no watcher plumbing
//! needed. Reads are lock-free.

use std::{sync::Arc, time::Duration};

use arc_swap::ArcSwap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

/// Lower bounds accepted by [`apply_patch`]. Below these the features stop
/// working sanely (announce storms; guard replacing nodes on a blip).
const MIN_NODE_ANNOUNCE_INTERVAL_SECS: u64 = 1;
const MIN_VOTER_REPLACE_TIMEOUT_SECS: u64 = 5;
const MIN_WORKER_LEASE_INTERVAL_SECS: u64 = 1;
const MIN_TASK_STUCK_REQUEUE_SECS: u64 = 5;
const MIN_WASM_SYNC_ANNOUNCE_INTERVAL_SECS: u64 = 1;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RuntimeConfig {
  pub version: u64,
  pub kv_request_timeout_ms: u64,
  /// Base node-announce interval in seconds, before cluster-size scaling
  /// (see `adaptive_announce_interval`).
  pub node_announce_interval_secs: u64,
  /// Seconds a member must stay unreachable before the membership guard
  /// acts on it (voter replaced / learner removed). Also the prune timeout
  /// for dead non-member nodes in the address book.
  pub voter_replace_timeout_secs: u64,
  /// Whether RocksDB writes (raft log + state machine) fsync the WAL on
  /// every write batch.
  ///
  /// - `true` (default): every committed batch is durable across power loss and OS crashes — the
  ///   strongest guarantee, at the cost of one fsync per raft write batch.
  /// - `false`: writes only reach the OS page cache; a machine crash can lose the tail of
  ///   acknowledged writes ON THIS NODE. Raft replication still protects committed entries as long
  ///   as a quorum keeps them, so this trades single-node durability for write throughput. Do not
  ///   disable on more than a minority of a group's voters.
  ///
  /// Hot-reloadable via `POST /config`; takes effect on the next write.
  pub rocksdb_sync_writes: bool,
  /// Worker lease TTL in seconds: how long a lease stays valid after a
  /// renewal. Raise it for deployments whose control plane forwards renewals
  /// slowly; the scheduler treats an expired lease as a dead worker and
  /// requeues its tasks.
  pub worker_lease_ttl_secs: u64,
  /// How often each worker renews its lease. Must stay well below the TTL
  /// (validated: interval < ttl) so a single missed renewal round does not
  /// expire the lease.
  pub worker_lease_interval_secs: u64,
  /// A task stuck in Assigned/Running on a LIVE worker for longer than this
  /// is returned to the queue. Raise it for long-running task kinds (high
  /// fuel budget WASM, slow webhooks) so they are not requeued mid-run.
  pub task_stuck_requeue_secs: u64,
  /// Wasm module inventory announce cadence (gossipsub) in seconds. Also
  /// the effective retry cadence for stalled module downloads. Lower it on
  /// small/fast clusters for snappier propagation; raise it on large
  /// clusters or slow networks to cut gossip traffic.
  pub wasm_sync_announce_interval_secs: u64,
}

impl Default for RuntimeConfig {
  fn default() -> Self {
    Self {
      version: 0,
      kv_request_timeout_ms: 5_000,
      node_announce_interval_secs: crate::app::NODE_ANNOUNCE_INTERVAL.as_secs(),
      voter_replace_timeout_secs: 300,
      rocksdb_sync_writes: true,
      worker_lease_ttl_secs: 30,
      worker_lease_interval_secs: 10,
      task_stuck_requeue_secs: 60,
      wasm_sync_announce_interval_secs: crate::wasm_sync::service::WASM_SYNC_ANNOUNCE_INTERVAL
        .as_secs(),
    }
  }
}

impl RuntimeConfig {
  pub fn node_announce_interval(&self) -> Duration {
    Duration::from_secs(self.node_announce_interval_secs)
  }

  pub fn voter_replace_timeout(&self) -> Duration {
    Duration::from_secs(self.voter_replace_timeout_secs)
  }

  pub fn worker_lease_interval(&self) -> Duration {
    Duration::from_secs(self.worker_lease_interval_secs)
  }

  pub fn wasm_sync_announce_interval(&self) -> Duration {
    Duration::from_secs(self.wasm_sync_announce_interval_secs)
  }
}

/// Partial update: only the provided fields change.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfigPatch {
  pub expected_version: u64,
  pub kv_request_timeout_ms: Option<u64>,
  pub node_announce_interval_secs: Option<u64>,
  pub voter_replace_timeout_secs: Option<u64>,
  pub rocksdb_sync_writes: Option<bool>,
  pub worker_lease_ttl_secs: Option<u64>,
  pub worker_lease_interval_secs: Option<u64>,
  pub task_stuck_requeue_secs: Option<u64>,
  pub wasm_sync_announce_interval_secs: Option<u64>,
}

static RUNTIME_CONFIG: Lazy<ArcSwap<RuntimeConfig>> =
  Lazy::new(|| ArcSwap::from_pointee(RuntimeConfig::default()));

/// Current configuration (lock-free load).
pub fn current() -> Arc<RuntimeConfig> {
  RUNTIME_CONFIG.load_full()
}

/// Install the startup configuration (from CLI options).
pub fn install(config: RuntimeConfig) {
  RUNTIME_CONFIG.store(Arc::new(config));
  metrics::gauge!("runtime_config_rocksdb_sync_writes_enabled").set(
    if current().rocksdb_sync_writes {
      1.0
    } else {
      0.0
    },
  );
}

/// Validate and atomically apply a partial update; returns the new config.
pub fn apply_patch(patch: RuntimeConfigPatch) -> Result<Arc<RuntimeConfig>, String> {
  apply_patch_with_previous(patch)
    .map(|change| change.after)
    .map_err(|err| err.to_string())
}

#[derive(Debug)]
pub(crate) struct RuntimeConfigChange {
  pub before: Arc<RuntimeConfig>,
  pub after: Arc<RuntimeConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuntimeConfigError {
  Invalid(String),
  Conflict {
    expected_version: u64,
    current_version: u64,
  },
  VersionExhausted,
}

impl std::fmt::Display for RuntimeConfigError {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::Invalid(message) => formatter.write_str(message),
      Self::Conflict {
        expected_version,
        current_version,
      } => write!(
        formatter,
        "runtime config version conflict: expected {expected_version}, current {current_version}"
      ),
      Self::VersionExhausted => formatter.write_str("runtime config version exhausted"),
    }
  }
}

impl std::error::Error for RuntimeConfigError {}

impl From<String> for RuntimeConfigError {
  fn from(message: String) -> Self {
    Self::Invalid(message)
  }
}

impl From<&str> for RuntimeConfigError {
  fn from(message: &str) -> Self {
    Self::Invalid(message.to_owned())
  }
}

pub(crate) fn apply_patch_with_previous(
  patch: RuntimeConfigPatch,
) -> Result<RuntimeConfigChange, RuntimeConfigError> {
  apply_patch_to(&RUNTIME_CONFIG, patch)
}

fn apply_patch_to(
  store: &ArcSwap<RuntimeConfig>,
  patch: RuntimeConfigPatch,
) -> Result<RuntimeConfigChange, RuntimeConfigError> {
  let before = store.load_full();
  if before.version != patch.expected_version {
    return Err(RuntimeConfigError::Conflict {
      expected_version: patch.expected_version,
      current_version: before.version,
    });
  }
  if let Some(timeout) = patch.kv_request_timeout_ms
    && !(100 ..= 120_000).contains(&timeout)
  {
    return Err("kv_request_timeout_ms must be between 100 and 120000".into());
  }
  if let Some(secs) = patch.node_announce_interval_secs
    && secs < MIN_NODE_ANNOUNCE_INTERVAL_SECS
  {
    return Err(
      format!(
        "node_announce_interval_secs must be >= {MIN_NODE_ANNOUNCE_INTERVAL_SECS}, got {secs}"
      )
      .into(),
    );
  }
  if let Some(secs) = patch.voter_replace_timeout_secs
    && secs < MIN_VOTER_REPLACE_TIMEOUT_SECS
  {
    return Err(
      format!("voter_replace_timeout_secs must be >= {MIN_VOTER_REPLACE_TIMEOUT_SECS}, got {secs}")
        .into(),
    );
  }
  if let Some(secs) = patch.worker_lease_interval_secs
    && secs < MIN_WORKER_LEASE_INTERVAL_SECS
  {
    return Err(
      format!("worker_lease_interval_secs must be >= {MIN_WORKER_LEASE_INTERVAL_SECS}, got {secs}")
        .into(),
    );
  }
  if let Some(secs) = patch.task_stuck_requeue_secs
    && secs < MIN_TASK_STUCK_REQUEUE_SECS
  {
    return Err(
      format!("task_stuck_requeue_secs must be >= {MIN_TASK_STUCK_REQUEUE_SECS}, got {secs}")
        .into(),
    );
  }
  if let Some(secs) = patch.wasm_sync_announce_interval_secs
    && secs < MIN_WASM_SYNC_ANNOUNCE_INTERVAL_SECS
  {
    return Err(
      format!(
        "wasm_sync_announce_interval_secs must be >= {MIN_WASM_SYNC_ANNOUNCE_INTERVAL_SECS}, got \
         {secs}"
      )
      .into(),
    );
  }
  // The TTL must comfortably outlive the renewal interval, or a single slow
  // renewal expires the lease and the scheduler requeues live workers' tasks.
  {
    let ttl = patch
      .worker_lease_ttl_secs
      .unwrap_or(before.worker_lease_ttl_secs);
    let interval = patch
      .worker_lease_interval_secs
      .unwrap_or(before.worker_lease_interval_secs);
    if ttl <= interval {
      return Err(
        format!(
          "worker_lease_ttl_secs ({ttl}) must be greater than worker_lease_interval_secs          \
           ({interval})"
        )
        .into(),
      );
    }
  }

  let after = Arc::new({
    let mut next = (*before).clone();
    next.version = before
      .version
      .checked_add(1)
      .ok_or(RuntimeConfigError::VersionExhausted)?;
    if let Some(timeout) = patch.kv_request_timeout_ms {
      next.kv_request_timeout_ms = timeout;
    }
    if let Some(secs) = patch.node_announce_interval_secs {
      next.node_announce_interval_secs = secs;
    }
    if let Some(secs) = patch.voter_replace_timeout_secs {
      next.voter_replace_timeout_secs = secs;
    }
    if let Some(sync) = patch.rocksdb_sync_writes {
      next.rocksdb_sync_writes = sync;
    }
    if let Some(secs) = patch.worker_lease_ttl_secs {
      next.worker_lease_ttl_secs = secs;
    }
    if let Some(secs) = patch.worker_lease_interval_secs {
      next.worker_lease_interval_secs = secs;
    }
    if let Some(secs) = patch.task_stuck_requeue_secs {
      next.task_stuck_requeue_secs = secs;
    }
    if let Some(secs) = patch.wasm_sync_announce_interval_secs {
      next.wasm_sync_announce_interval_secs = secs;
    }
    next
  });

  let previous = store.compare_and_swap(&before, after.clone());
  if !Arc::ptr_eq(&before, &previous) {
    return Err(RuntimeConfigError::Conflict {
      expected_version: patch.expected_version,
      current_version: previous.version,
    });
  }
  metrics::gauge!("runtime_config_rocksdb_sync_writes_enabled").set(
    if store.load().rocksdb_sync_writes {
      1.0
    } else {
      0.0
    },
  );
  Ok(RuntimeConfigChange { before, after })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn request_timeout_has_safe_bounds() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    for timeout in [0, 99, 120_001] {
      assert!(
        apply_patch_to(
          &store,
          RuntimeConfigPatch {
            kv_request_timeout_ms: Some(timeout),
            ..Default::default()
          }
        )
        .is_err()
      );
    }
    assert_eq!(RuntimeConfig::default().kv_request_timeout_ms, 5_000);
  }

  #[test]
  fn patch_updates_only_provided_fields() {
    let store = ArcSwap::from_pointee(RuntimeConfig {
      node_announce_interval_secs: 20,
      voter_replace_timeout_secs: 300,
      ..RuntimeConfig::default()
    });

    let updated = apply_patch_to(
      &store,
      RuntimeConfigPatch {
        voter_replace_timeout_secs: Some(60),
        ..Default::default()
      },
    )
    .expect("apply patch");
    assert_eq!(updated.before.version, 0);
    assert_eq!(updated.before.voter_replace_timeout_secs, 300);
    assert_eq!(updated.after.version, 1);
    assert_eq!(updated.after.node_announce_interval_secs, 20);
    assert_eq!(updated.after.voter_replace_timeout_secs, 60);
    assert_eq!(store.load().voter_replace_timeout_secs, 60);
  }

  #[test]
  fn wasm_sync_announce_interval_is_patchable_and_bounded() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    let updated = apply_patch_to(
      &store,
      RuntimeConfigPatch {
        wasm_sync_announce_interval_secs: Some(120),
        ..Default::default()
      },
    )
    .expect("apply patch");
    assert_eq!(updated.after.wasm_sync_announce_interval_secs, 120);
    assert_eq!(
      updated.after.wasm_sync_announce_interval(),
      Duration::from_secs(120)
    );
    assert!(
      apply_patch_to(
        &store,
        RuntimeConfigPatch {
          expected_version: 1,
          wasm_sync_announce_interval_secs: Some(0),
          ..Default::default()
        }
      )
      .is_err()
    );
  }

  #[test]
  fn patch_rejects_out_of_range_values() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    assert!(
      apply_patch_to(
        &store,
        RuntimeConfigPatch {
          node_announce_interval_secs: Some(0),
          ..Default::default()
        }
      )
      .is_err()
    );
    assert!(
      apply_patch_to(
        &store,
        RuntimeConfigPatch {
          voter_replace_timeout_secs: Some(1),
          ..Default::default()
        }
      )
      .is_err()
    );
  }

  #[test]
  fn patch_requires_explicit_version_in_json() {
    for body in [
      r#"{"rocksdb_sync_writes":false}"#,
      r#"{"expected_version":null}"#,
      r#"{"expected_version":-1}"#,
      r#"{"expected_version":0,"version":1}"#,
    ] {
      assert!(sonic_rs::from_str::<RuntimeConfigPatch>(body).is_err());
    }
    let patch = sonic_rs::from_str::<RuntimeConfigPatch>(
      r#"{"expected_version":0,"rocksdb_sync_writes":false}"#,
    )
    .expect("explicit CAS version");
    assert_eq!(patch.expected_version, 0);
    assert_eq!(patch.rocksdb_sync_writes, Some(false));
  }

  #[test]
  fn stale_version_cannot_change_config() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    let change = apply_patch_to(
      &store,
      RuntimeConfigPatch {
        voter_replace_timeout_secs: Some(60),
        ..Default::default()
      },
    )
    .expect("first update");
    let error = apply_patch_to(
      &store,
      RuntimeConfigPatch {
        rocksdb_sync_writes: Some(false),
        ..Default::default()
      },
    )
    .expect_err("stale version");
    assert_eq!(
      error,
      RuntimeConfigError::Conflict {
        expected_version: 0,
        current_version: 1,
      }
    );
    assert!(Arc::ptr_eq(&store.load_full(), &change.after));
    let second = apply_patch_to(
      &store,
      RuntimeConfigPatch {
        expected_version: 1,
        ..Default::default()
      },
    )
    .expect("fresh version");
    assert_eq!(second.after.version, 2);
  }

  #[test]
  fn invalid_patch_preserves_snapshot_and_version() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    let before = store.load_full();
    for patch in [
      RuntimeConfigPatch {
        worker_lease_ttl_secs: Some(10),
        ..Default::default()
      },
      RuntimeConfigPatch {
        worker_lease_interval_secs: Some(30),
        ..Default::default()
      },
    ] {
      assert!(matches!(
        apply_patch_to(&store, patch),
        Err(RuntimeConfigError::Invalid(_))
      ));
      assert!(Arc::ptr_eq(&store.load_full(), &before));
    }
  }

  #[test]
  fn concurrent_patches_have_one_winner() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    let barrier = std::sync::Barrier::new(8);
    let results = std::thread::scope(|scope| {
      let handles = (0 .. 8)
        .map(|index| {
          let store = &store;
          let barrier = &barrier;
          scope.spawn(move || {
            barrier.wait();
            apply_patch_to(
              store,
              RuntimeConfigPatch {
                voter_replace_timeout_secs: Some(100 + index),
                ..Default::default()
              },
            )
          })
        })
        .collect::<Vec<_>>();
      handles
        .into_iter()
        .map(|handle| handle.join().expect("update thread"))
        .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
      results
        .iter()
        .filter(|result| matches!(result, Err(RuntimeConfigError::Conflict { .. })))
        .count(),
      7
    );
    assert_eq!(store.load().version, 1);
  }

  #[test]
  fn concurrent_lease_patches_cannot_break_validation() {
    let store = ArcSwap::from_pointee(RuntimeConfig::default());
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
      let ttl_update = scope.spawn(|| {
        barrier.wait();
        apply_patch_to(
          &store,
          RuntimeConfigPatch {
            worker_lease_ttl_secs: Some(11),
            ..Default::default()
          },
        )
      });
      let interval_update = scope.spawn(|| {
        barrier.wait();
        apply_patch_to(
          &store,
          RuntimeConfigPatch {
            worker_lease_interval_secs: Some(20),
            ..Default::default()
          },
        )
      });
      [
        ttl_update.join().expect("TTL update"),
        interval_update.join().expect("interval update"),
      ]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    let config = store.load_full();
    assert!(config.worker_lease_ttl_secs > config.worker_lease_interval_secs);
    let retry = RuntimeConfigPatch {
      expected_version: config.version,
      worker_lease_ttl_secs: Some(11),
      worker_lease_interval_secs: Some(20),
      ..Default::default()
    };
    assert!(matches!(
      apply_patch_to(&store, retry),
      Err(RuntimeConfigError::Invalid(_))
    ));
    assert!(Arc::ptr_eq(&store.load_full(), &config));
  }

  #[test]
  fn version_never_wraps() {
    let store = ArcSwap::from_pointee(RuntimeConfig {
      version: u64::MAX,
      ..Default::default()
    });
    let before = store.load_full();
    let error = apply_patch_to(
      &store,
      RuntimeConfigPatch {
        expected_version: u64::MAX,
        ..Default::default()
      },
    )
    .expect_err("version exhausted");
    assert_eq!(error, RuntimeConfigError::VersionExhausted);
    assert!(Arc::ptr_eq(&store.load_full(), &before));
  }
}
