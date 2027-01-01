//! Shared state-machine request/response types for this crate.
//!
//! Besides the generic KV commands, the state machine understands
//! task-native commands (octopii-style: a task is just a replicated
//! domain command). Task state transitions and their secondary indexes are
//! applied ATOMICALLY inside `apply()`; task EXECUTION never happens there —
//! workers claim tasks and run the side effects on exactly one node.
//!
//! Determinism rule: every timestamp in these commands is supplied by the
//! proposer. `apply()` must never read the clock.

use std::fmt;

use serde::{Deserialize, Serialize};

pub const INTERNAL_KEY_PREFIX: &str = "\0";
pub const RANGE_FENCE_STATE_KEY: &str = "\0__range_fences";
pub const RANGE_FENCED_RESPONSE: &str = "\0__range_fenced";
pub const SHARD_TOPOLOGY_KEY: &str = "\0__shard_topology";
pub const SHARD_TOPOLOGY_VERSION_KEY: &str = "\0__shard_topology_version";
pub const MOVED_PREFIX: &str = "MOVED:";
pub const RANGE_MIGRATION_STATE_KEY: &str = "\0__range_migration";
pub const RANGE_IMPORT_STATE_KEY: &str = "\0__range_import";
pub const MIGRATION_REJECTED_RESPONSE: &str = "\0__migration_rejected";
pub const MIGRATION_SEGMENTS_KEY: &str = "\0__migration_segments";

pub fn migration_dirty_prefix(id: &str) -> String {
  format!("\0__migration_dirty/{id}/")
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct KvPair {
  pub key: String,
  pub value: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RangeFence {
  pub id: String,
  pub start: Option<String>,
  pub end: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RangeImport {
  pub range: RangeFence,
  pub attempt: u64,
  pub next_batch: u64,
  pub sealed: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct MigrationEntry {
  pub key: String,
  pub value: Option<String>,
}

impl RangeFence {
  pub fn contains(&self, key: &str) -> bool {
    key_in_bounds(key, &self.start, &self.end)
  }
}

pub fn key_in_bounds(key: &str, start: &Option<String>, end: &Option<String>) -> bool {
  start.as_deref().is_none_or(|s| key >= s) && end.as_deref().is_none_or(|e| key < e)
}

pub fn bounds_overlap(
  a_start: &Option<String>,
  a_end: &Option<String>,
  b_start: &Option<String>,
  b_end: &Option<String>,
) -> bool {
  let a_below_b = b_end
    .as_deref()
    .is_none_or(|be| a_start.as_deref().is_none_or(|as_| as_ < be));
  let b_below_a = a_end
    .as_deref()
    .is_none_or(|ae| b_start.as_deref().is_none_or(|bs| bs < ae));
  a_below_b && b_below_a
}

/// A request to the replicated state machine: the generic KV commands plus
/// the task domain, kept as a SEPARATE enum ([`TaskRequest`]) so only the
/// task subsystem deals with task commands.
///
/// `#[serde(untagged)]` on the `Task` variant erases the wrapper on the
/// wire: `Request::Task(TaskRequest::TaskEnqueue { .. })` still serializes
/// as `{"TaskEnqueue":{..}}`, byte-identical to the historical flat enum,
/// so raft log entries written before the split keep decoding.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Request {
  Set {
    key: String,
    value: String,
  },
  Delete {
    key: String,
  },
  BatchSet {
    entries: Vec<KvPair>,
  },
  ApplyRange {
    start: Option<String>,
    end: Option<String>,
    clear_range: bool,
    entries: Vec<KvPair>,
  },
  DeleteRange {
    start: Option<String>,
    end: Option<String>,
  },
  FenceRange {
    id: String,
    start: Option<String>,
    end: Option<String>,
  },
  BeginRangeMigration {
    range: RangeFence,
  },
  CompleteRangeMigration {
    id: String,
  },
  PrepareRangeImport {
    range: RangeFence,
    attempt: u64,
  },
  ImportMigrationBatch {
    id: String,
    attempt: u64,
    batch_seq: u64,
    entries: Vec<MigrationEntry>,
  },
  SealRangeImport {
    id: String,
    attempt: u64,
    batches: u64,
  },
  ActivateRangeImport {
    id: String,
  },
  ShardTopologyCas {
    expected_version: u64,
    data: String,
  },
  MetadataUpdate {
    cluster_id: String,
    update: crate::metadata::MetadataUpdate,
  },
  #[serde(untagged)]
  Task(TaskRequest),
}

impl From<TaskRequest> for Request {
  fn from(task: TaskRequest) -> Self {
    Request::Task(task)
  }
}

/// Task-domain commands of the replicated state machine (octopii-style: a
/// task transition is just a replicated domain command). Only the "tasks"
/// raft group ever carries these.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum TaskRequest {
  /// Enqueue a task. Deduplicates on `idem_key` inside apply().
  TaskEnqueue {
    id: String,
    /// Serialized task arguments (JSON), opaque to the state machine.
    payload: String,
    /// Unix seconds after which the task may be scheduled.
    run_at: u64,
    idem_key: Option<String>,
    /// Submission time (proposer-supplied), stamped as `created_at`.
    /// `serde(default)` keeps older log entries decodable.
    #[serde(default)]
    created_at: u64,
  },
  /// Leader schedules a queued task to a worker (moves queued → assigned).
  /// `now` (proposer-supplied) stamps the record's `updated_at` for
  /// stuck-task detection.
  TaskAssign {
    id: String,
    node_id: String,
    lease_epoch: u64,
    now: u64,
  },
  /// Worker atomically claims its assigned task (assigned → running).
  /// Succeeds only when (node_id, lease_epoch) match the record.
  TaskClaim {
    id: String,
    node_id: String,
    lease_epoch: u64,
    now: u64,
  },
  /// Worker marks its running task as past the point of no return, BEFORE
  /// performing an irreversible side effect (renegade's `Running.committed`
  /// pattern). Fenced like an ack: succeeds only when (node_id, lease_epoch)
  /// match the record. Once committed, `TaskRequeue` refuses to re-queue the
  /// task and fails it terminally instead — a re-run could duplicate the
  /// side effect. The worker must abort the side effect if this command is
  /// rejected: winning this raft write is what resolves the race against a
  /// concurrent requeue.
  TaskMarkCommitted {
    id: String,
    node_id: String,
    lease_epoch: u64,
    /// Commit time (proposer-supplied), stamped as `updated_at`.
    #[serde(default)]
    now: u64,
  },
  /// Worker reports success (running → done). Stale acks are rejected.
  TaskDone {
    id: String,
    node_id: String,
    lease_epoch: u64,
    attempts: u32,
    /// Completion time (proposer-supplied), stamped as `completed_at`.
    #[serde(default)]
    now: u64,
    /// Execution result produced by the handler (opaque JSON), stored on
    /// the record until vacuumed.
    #[serde(default)]
    result: Option<String>,
  },
  /// Worker reports failure. `retry_at > 0` re-queues with that run_at
  /// (running → queued); `retry_at == 0` marks the task failed permanently.
  TaskFail {
    id: String,
    node_id: String,
    lease_epoch: u64,
    attempts: u32,
    error: String,
    retry_at: u64,
    /// Failure time (proposer-supplied); stamps `completed_at` on
    /// permanent failure and `updated_at` on retry.
    #[serde(default)]
    now: u64,
  },
  /// Leader returns an assigned/running task of an inactive worker to the
  /// queue.
  TaskRequeue { id: String },
  /// Operator-driven dead-letter replay: return a permanently FAILED task
  /// to the queue with a fresh attempt budget. Committed tasks are refused —
  /// their side effect may already have executed, so a re-run could
  /// duplicate it (reconcile instead).
  TaskReplay {
    id: String,
    /// Replay time (proposer-supplied): stamps `updated_at` and becomes the
    /// new `run_at`, so the task is due immediately.
    #[serde(default)]
    now: u64,
  },
  /// Leader-driven retention cleanup: delete the listed TERMINAL
  /// (done/failed) task records, their terminal-index entries, and their
  /// idempotency keys. The leader picks the ids OUTSIDE apply (scan of the
  /// terminal index against the retention cutoff); apply only re-validates
  /// per id, keeping the command deterministic on every replica.
  TaskVacuum { ids: Vec<String> },
  /// Worker lease heartbeat record.
  WorkerLease {
    node_id: String,
    worker_name: String,
    lease_epoch: u64,
    expires_at: u64,
  },
}

impl fmt::Display for TaskRequest {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      TaskRequest::TaskEnqueue { id, .. } => write!(f, "TaskEnqueue {{ id: {id} }}"),
      TaskRequest::TaskAssign { id, node_id, .. } => {
        write!(f, "TaskAssign {{ id: {id}, node: {node_id} }}")
      }
      TaskRequest::TaskClaim { id, node_id, .. } => {
        write!(f, "TaskClaim {{ id: {id}, node: {node_id} }}")
      }
      TaskRequest::TaskMarkCommitted { id, node_id, .. } => {
        write!(f, "TaskMarkCommitted {{ id: {id}, node: {node_id} }}")
      }
      TaskRequest::TaskDone { id, .. } => write!(f, "TaskDone {{ id: {id} }}"),
      TaskRequest::TaskFail { id, .. } => write!(f, "TaskFail {{ id: {id} }}"),
      TaskRequest::TaskRequeue { id } => write!(f, "TaskRequeue {{ id: {id} }}"),
      TaskRequest::TaskReplay { id, .. } => write!(f, "TaskReplay {{ id: {id} }}"),
      TaskRequest::TaskVacuum { ids } => write!(f, "TaskVacuum {{ ids: {} }}", ids.len()),
      TaskRequest::WorkerLease { node_id, .. } => write!(f, "WorkerLease {{ node: {node_id} }}"),
    }
  }
}

impl Request {
  pub(crate) fn is_bulk(&self) -> bool {
    match self {
      Self::Set { key, value } => key.len().saturating_add(value.len()) >= 64 * 1024,
      Self::BatchSet { .. }
      | Self::ApplyRange { .. }
      | Self::DeleteRange { .. }
      | Self::FenceRange { .. }
      | Self::CompleteRangeMigration { .. }
      | Self::PrepareRangeImport { .. }
      | Self::ImportMigrationBatch { .. }
      | Self::SealRangeImport { .. } => true,
      _ => false,
    }
  }

  pub fn set(key: impl Into<String>, value: impl Into<String>) -> Self {
    Request::Set {
      key: key.into(),
      value: value.into(),
    }
  }

  pub fn delete(key: impl Into<String>) -> Self {
    Request::Delete { key: key.into() }
  }
}

impl fmt::Display for Request {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Request::Set { key, value } => write!(f, "Set {{ key: {}, value: {} }}", key, value),
      Request::Delete { key } => write!(f, "Delete {{ key: {} }}", key),
      Request::BatchSet { entries } => write!(f, "BatchSet {{ entries: {} }}", entries.len()),
      Request::ApplyRange {
        clear_range,
        entries,
        ..
      } => write!(
        f,
        "ApplyRange {{ clear_range: {clear_range}, entries: {} }}",
        entries.len()
      ),
      Request::DeleteRange { .. } => write!(f, "DeleteRange"),
      Request::FenceRange { id, .. } => write!(f, "FenceRange {{ id: {id} }}"),
      Request::BeginRangeMigration { range } => {
        write!(f, "BeginRangeMigration {{ id: {} }}", range.id)
      }
      Request::CompleteRangeMigration { id } => write!(f, "CompleteRangeMigration {{ id: {id} }}"),
      Request::PrepareRangeImport { range, .. } => {
        write!(f, "PrepareRangeImport {{ id: {} }}", range.id)
      }
      Request::ImportMigrationBatch { id, entries, .. } => write!(
        f,
        "ImportMigrationBatch {{ id: {id}, entries: {} }}",
        entries.len()
      ),
      Request::SealRangeImport { id, .. } => write!(f, "SealRangeImport {{ id: {id} }}"),
      Request::ActivateRangeImport { id } => write!(f, "ActivateRangeImport {{ id: {id} }}"),
      Request::ShardTopologyCas {
        expected_version, ..
      } => {
        write!(
          f,
          "ShardTopologyCas {{ expected_version: {expected_version} }}"
        )
      }
      Request::Task(task) => fmt::Display::fmt(task, f),
      Request::MetadataUpdate { cluster_id, .. } => {
        write!(f, "MetadataUpdate {{ cluster_id: {cluster_id} }}")
      }
    }
  }
}

/// A response from the KV store.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Response {
  pub value: Option<String>,
}

impl Response {
  pub fn new(value: impl Into<String>) -> Self {
    Response {
      value: Some(value.into()),
    }
  }

  pub fn none() -> Self {
    Response { value: None }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  /// The `Task` wrapper must be invisible on the wire: log entries written
  /// before the enum split used the flat externally-tagged form, and the
  /// nested enum must keep both encoding and decoding byte-identical.
  #[test]
  fn task_variant_serializes_flat() {
    let request = Request::Task(TaskRequest::TaskRequeue {
      id: "t1".to_string(),
    });
    let json = sonic_rs::to_string(&request).expect("encode");
    assert_eq!(json, r#"{"TaskRequeue":{"id":"t1"}}"#);

    let decoded: Request = sonic_rs::from_str(&json).expect("decode");
    match decoded {
      Request::Task(TaskRequest::TaskRequeue { id }) => assert_eq!(id, "t1"),
      other => panic!("expected TaskRequeue, got {other:?}"),
    }
  }

  #[test]
  fn kv_variants_unchanged() {
    let json = sonic_rs::to_string(&Request::set("k", "v")).expect("encode");
    assert_eq!(json, r#"{"Set":{"key":"k","value":"v"}}"#);
    let decoded: Request = sonic_rs::from_str(&json).expect("decode");
    assert!(matches!(decoded, Request::Set { .. }));
  }

  /// A pre-split log entry (flat WorkerLease) decodes into the nested form.
  #[test]
  fn legacy_flat_task_entry_decodes() {
    let legacy =
      r#"{"WorkerLease":{"node_id":"n1","worker_name":"w","lease_epoch":3,"expires_at":99}}"#;
    let decoded: Request = sonic_rs::from_str(legacy).expect("decode legacy");
    match decoded {
      Request::Task(TaskRequest::WorkerLease {
        node_id,
        lease_epoch,
        ..
      }) => {
        assert_eq!(node_id, "n1");
        assert_eq!(lease_epoch, 3);
      }
      other => panic!("expected WorkerLease, got {other:?}"),
    }
  }
}
