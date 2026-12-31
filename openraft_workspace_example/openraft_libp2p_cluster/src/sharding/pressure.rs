use std::{
  collections::{BTreeMap, VecDeque},
  path::Path,
  sync::{Mutex, OnceLock},
  time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::scheduling::SchedulingPolicy;
use crate::{
  GroupId, GroupRegistry,
  proto::raft_kv::{RaftKvRequest, raft_kv_request::Op},
};

const WINDOW_SECS: u64 = 5;
const MAX_GROUPS: usize = 4096;
const MAX_KEYS: usize = 256;

pub(super) struct Observation {
  group: GroupId,
  key_hash: u64,
  write: bool,
}

struct Bucket {
  second: u64,
  reads: u64,
  writes: u64,
  keys: BTreeMap<u64, KeyEstimate>,
}

#[derive(Clone, Copy)]
struct KeyEstimate {
  count: u64,
  error: u64,
}

impl Bucket {
  fn record_key(&mut self, key: u64) {
    if let Some(estimate) = self.keys.get_mut(&key) {
      estimate.count = estimate.count.saturating_add(1);
    } else if self.keys.len() < MAX_KEYS {
      self.keys.insert(key, KeyEstimate { count: 1, error: 0 });
    } else if let Some((&victim, estimate)) =
      self.keys.iter().min_by_key(|(_, estimate)| estimate.count)
    {
      let error = estimate.count;
      self.keys.remove(&victim);
      self.keys.insert(
        key,
        KeyEstimate {
          count: error.saturating_add(1),
          error,
        },
      );
    }
  }
}

struct GroupActivity {
  started_millis: u64,
  buckets: VecDeque<Bucket>,
}

struct ActivityWindow {
  origin: Instant,
  groups: BTreeMap<GroupId, GroupActivity>,
}

fn activity_window() -> &'static Mutex<ActivityWindow> {
  static WINDOW: OnceLock<Mutex<ActivityWindow>> = OnceLock::new();
  WINDOW.get_or_init(|| {
    Mutex::new(ActivityWindow {
      origin: Instant::now(),
      groups: BTreeMap::new(),
    })
  })
}

pub(super) fn request_observation(
  registry: &GroupRegistry,
  request: &RaftKvRequest,
) -> Option<Observation> {
  let (key, write) = match &request.op {
    Some(Op::Get(operation)) => (&operation.key, false),
    Some(Op::Set(operation)) => (&operation.key, true),
    Some(Op::Update(operation)) => (&operation.key, true),
    Some(Op::Delete(operation)) => (&operation.key, true),
    _ => return None,
  };
  let topology = registry.shard_topology()?;
  let group = if !request.local_physical
    && super::routing_index::is_collection(&topology, &request.group_id)
  {
    super::routing_index::group_for_key(&topology, &request.group_id, key)?
  } else {
    request.group_id.clone()
  };
  Some(Observation {
    group,
    key_hash: xxhash_rust::xxh3::xxh3_64(key.as_bytes()),
    write,
  })
}

pub(super) fn record(observation: Observation) {
  let Ok(mut window) = activity_window().lock() else {
    return;
  };
  let elapsed = window.origin.elapsed();
  window.record_at(
    observation,
    elapsed.as_millis().min(u128::from(u64::MAX)) as u64,
  );
}

impl ActivityWindow {
  fn record_at(&mut self, observation: Observation, elapsed_millis: u64) {
    let second = elapsed_millis / 1000;
    let window = self;
    if window.groups.len() >= MAX_GROUPS && !window.groups.contains_key(&observation.group) {
      window.groups.retain(|_, activity| {
        activity
          .buckets
          .back()
          .is_some_and(|bucket| second.saturating_sub(bucket.second) < WINDOW_SECS)
      });
      if window.groups.len() >= MAX_GROUPS {
        return;
      }
    }
    let activity = window
      .groups
      .entry(observation.group)
      .or_insert_with(|| GroupActivity {
        started_millis: elapsed_millis,
        buckets: VecDeque::new(),
      });
    let buckets = &mut activity.buckets;
    while buckets
      .front()
      .is_some_and(|bucket| second.saturating_sub(bucket.second) >= WINDOW_SECS)
    {
      buckets.pop_front();
    }
    if buckets.is_empty() {
      activity.started_millis = elapsed_millis;
    }
    if buckets.back().is_none_or(|bucket| bucket.second != second) {
      buckets.push_back(Bucket {
        second,
        reads: 0,
        writes: 0,
        keys: BTreeMap::new(),
      });
    }
    let Some(bucket) = buckets.back_mut() else {
      return;
    };
    if observation.write {
      bucket.writes = bucket.writes.saturating_add(1);
    } else {
      bucket.reads = bucket.reads.saturating_add(1);
    }
    bucket.record_key(observation.key_hash);
  }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Activity {
  pub read_qps_milli: u64,
  pub write_qps_milli: u64,
  pub hot_key_qps_milli: u64,
  pub observed_millis: u64,
  pub observation_count: u64,
  pub hot_key_error_qps_milli: u64,
  pub window_complete: bool,
}

impl Activity {
  pub fn merge(&mut self, other: &Self) {
    if !other.ready() {
      return;
    }
    self.window_complete = if self.observation_count == 0 {
      other.window_complete
    } else {
      self.window_complete && other.window_complete
    };
    self.observed_millis = if self.observation_count == 0 {
      other.observed_millis
    } else {
      self.observed_millis.min(other.observed_millis)
    };
    self.observation_count = self
      .observation_count
      .saturating_add(other.observation_count);
    self.hot_key_error_qps_milli = self
      .hot_key_error_qps_milli
      .saturating_add(other.hot_key_error_qps_milli);
    self.read_qps_milli = self.read_qps_milli.saturating_add(other.read_qps_milli);
    self.write_qps_milli = self.write_qps_milli.saturating_add(other.write_qps_milli);
    self.hot_key_qps_milli = self.hot_key_qps_milli.max(other.hot_key_qps_milli);
  }

  pub fn pressure(&self, policy: &SchedulingPolicy) -> u128 {
    if !self.ready() {
      return 0;
    }
    [
      (self.read_qps_milli, policy.read_qps_limit),
      (self.write_qps_milli, policy.write_qps_limit),
      (self.hot_key_qps_milli, policy.hot_key_qps_limit),
    ]
    .into_iter()
    .filter(|(_, limit)| *limit > 0)
    .map(|(rate, limit)| u128::from(rate) * 1000 / u128::from(limit))
    .filter(|pressure| *pressure >= 1_000_000)
    .max()
    .unwrap_or(0)
  }

  fn ready(&self) -> bool {
    self.observed_millis >= 1000 && self.observation_count >= 32
  }
}

fn activity_snapshot() -> BTreeMap<GroupId, Activity> {
  let Ok(window) = activity_window().lock() else {
    return BTreeMap::new();
  };
  window.snapshot_at(
    window
      .origin
      .elapsed()
      .as_millis()
      .min(u128::from(u64::MAX)) as u64,
  )
}

impl ActivityWindow {
  fn snapshot_at(&self, elapsed_millis: u64) -> BTreeMap<GroupId, Activity> {
    let second = elapsed_millis / 1000;
    let window = self;
    window
      .groups
      .iter()
      .filter_map(|(group, activity)| {
        let mut keys: BTreeMap<u64, u64> = BTreeMap::new();
        let mut reads = 0u64;
        let mut writes = 0u64;
        let mut error = 0u64;
        for bucket in activity
          .buckets
          .iter()
          .filter(|bucket| second.saturating_sub(bucket.second) < WINDOW_SECS)
        {
          reads = reads.saturating_add(bucket.reads);
          writes = writes.saturating_add(bucket.writes);
          if bucket.keys.len() == MAX_KEYS {
            error =
              error.saturating_add(bucket.reads.saturating_add(bucket.writes) / MAX_KEYS as u64);
          }
          for (key, estimate) in &bucket.keys {
            let total = keys.entry(*key).or_default();
            *total = total.saturating_add(estimate.count.saturating_sub(estimate.error));
          }
        }
        let start = activity
          .started_millis
          .max(second.saturating_sub(WINDOW_SECS - 1).saturating_mul(1000));
        let observed_millis = elapsed_millis.saturating_sub(start).max(1);
        let rate = |count: u64| {
          (u128::from(count) * 1_000_000 / u128::from(observed_millis)).min(u128::from(u64::MAX))
            as u64
        };
        (reads > 0 || writes > 0).then(|| {
          (
            group.clone(),
            Activity {
              read_qps_milli: rate(reads),
              write_qps_milli: rate(writes),
              hot_key_qps_milli: rate(keys.values().copied().max().unwrap_or(0)),
              observed_millis,
              observation_count: reads.saturating_add(writes),
              hot_key_error_qps_milli: rate(error),
              window_complete: elapsed_millis.saturating_sub(activity.started_millis)
                >= WINDOW_SECS * 1000,
            },
          )
        })
      })
      .collect()
  }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct NodePressure {
  pub disk_total_bytes: Option<u64>,
  pub disk_free_bytes: Option<u64>,
  pub pending_compaction_bytes: u64,
  pub activity: BTreeMap<GroupId, Activity>,
  pub raft: super::raft_pressure::RaftDiagnostics,
}

impl NodePressure {
  pub fn accepts(&self, policy: &SchedulingPolicy, reserve_bytes: u64) -> bool {
    for (observed, limit) in [
      (
        self.raft.log_growth_per_sec,
        policy.max_raft_log_growth_per_sec,
      ),
      (
        self.raft.recent_leader_changes,
        policy.max_recent_leader_changes,
      ),
      (
        self.raft.recent_leaderless_events,
        policy.max_recent_leaderless_events,
      ),
    ] {
      if limit > 0 && observed.is_none_or(|observed| observed >= limit) {
        return false;
      }
    }
    if policy.max_pending_compaction_bytes > 0
      && self.pending_compaction_bytes >= policy.max_pending_compaction_bytes
    {
      return false;
    }
    if policy.min_disk_free_bytes == 0 && policy.min_disk_free_per_mille == 0 {
      return true;
    }
    let (Some(total), Some(free)) = (self.disk_total_bytes, self.disk_free_bytes) else {
      return false;
    };
    total > 0
      && free.saturating_sub(reserve_bytes) >= policy.min_disk_free_bytes
      && u128::from(free.saturating_sub(reserve_bytes)) * 1000
        >= u128::from(total) * u128::from(policy.min_disk_free_per_mille)
  }

  pub fn rank(&self) -> (u64, u64) {
    let used_per_mille = match (self.disk_total_bytes, self.disk_free_bytes) {
      (Some(total), Some(free)) if total > 0 => {
        ((u128::from(total.saturating_sub(free)) * 1000) / u128::from(total)) as u64
      }
      _ => 1000,
    };
    let leader_load = self.raft.leader_count.unwrap_or(8191).min(8191);
    let write_load = self
      .raft
      .log_growth_per_sec
      .map(|growth| {
        if growth == 0 {
          0
        } else {
          u64::from(growth.ilog2()) + 1
        }
      })
      .unwrap_or(127);
    let load = self
      .pending_compaction_bytes
      .saturating_mul(1 << 20)
      .saturating_add((leader_load << 7) | write_load);
    (used_per_mille, load)
  }
}

fn parse_disk_space(output: &str) -> Option<(u64, u64)> {
  let fields: Vec<_> = output.lines().last()?.split_whitespace().collect();
  let total = fields.get(1)?.parse::<u64>().ok()?.checked_mul(1024)?;
  let free = fields.get(3)?.parse::<u64>().ok()?.checked_mul(1024)?;
  (total > 0 && free <= total).then_some((total, free))
}

pub(super) async fn node_pressure(registry: &GroupRegistry, db_path: &Path) -> NodePressure {
  let mut sample = NodePressure {
    activity: activity_snapshot(),
    raft: super::raft_pressure::sample(registry),
    ..Default::default()
  };
  if let Some(groups) = registry.all() {
    for handle in groups.values() {
      let pending = handle
        .kv_data
        .primary_db()
        .property_int_value("rocksdb.estimate-pending-compaction-bytes")
        .ok()
        .flatten()
        .unwrap_or(0);
      sample.pending_compaction_bytes = sample.pending_compaction_bytes.saturating_add(pending);
    }
  }
  let mut command = tokio::process::Command::new("df");
  command
    .args(["-Pk"])
    .arg(db_path)
    .env("LC_ALL", "C")
    .kill_on_drop(true);
  if let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(1), command.output()).await
    && output.status.success()
    && let Ok(output) = std::str::from_utf8(&output.stdout)
    && let Some((total, free)) = parse_disk_space(output)
  {
    sample.disk_total_bytes = Some(total);
    sample.disk_free_bytes = Some(free);
  }
  sample
}

#[cfg(test)]
mod tests {
  use super::*;

  fn window() -> ActivityWindow {
    ActivityWindow {
      origin: Instant::now(),
      groups: BTreeMap::new(),
    }
  }

  fn observe(window: &mut ActivityWindow, key_hash: u64, elapsed_millis: u64) {
    window.record_at(
      Observation {
        group: "users".into(),
        key_hash,
        write: false,
      },
      elapsed_millis,
    );
  }

  #[test]
  fn startup_rates_use_observed_duration_but_wait_for_confidence() {
    let mut window = window();
    for _ in 0 .. 100 {
      observe(&mut window, 1, 0);
    }
    let policy = SchedulingPolicy {
      read_qps_limit: 50,
      ..Default::default()
    };
    let early = &window.snapshot_at(500)["users"];
    assert_eq!(early.read_qps_milli, 200_000);
    assert_eq!(early.observed_millis, 500);
    assert!(!early.window_complete);
    assert_eq!(early.pressure(&policy), 0);
    assert_eq!(
      window.snapshot_at(1000)["users"].pressure(&policy),
      2_000_000
    );
    assert!(window.snapshot_at(5000).is_empty());
    observe(&mut window, 1, 6000);
    assert_eq!(window.snapshot_at(6500)["users"].observation_count, 1);
    assert_eq!(window.snapshot_at(6500)["users"].observed_millis, 500);
    assert!(self::window().snapshot_at(6500).is_empty());
  }

  #[test]
  fn bounded_space_saving_detects_a_late_hot_key_without_inflating_counts() {
    let mut window = window();
    for key in 0 .. 4096 {
      observe(&mut window, key, 0);
    }
    for _ in 0 .. 1000 {
      observe(&mut window, 9999, 0);
    }
    assert_eq!(window.groups["users"].buckets[0].keys.len(), MAX_KEYS);
    let sample = &window.snapshot_at(1000)["users"];
    assert_eq!(sample.observation_count, 5096);
    assert_eq!(sample.hot_key_qps_milli, 1_000_000);
    assert!(sample.hot_key_error_qps_milli > 0);
    let mut merged = Activity::default();
    merged.merge(sample);
    merged.merge(sample);
    assert_eq!(merged.read_qps_milli, sample.read_qps_milli * 2);
    let mut cold = sample.clone();
    cold.observed_millis = 100;
    merged.merge(&cold);
    assert_eq!(merged.read_qps_milli, sample.read_qps_milli * 2);
    assert_eq!(merged.hot_key_qps_milli, sample.hot_key_qps_milli);
  }

  #[test]
  fn disk_reservations_and_unknown_metrics_fail_closed_when_configured() {
    let policy = SchedulingPolicy {
      min_disk_free_bytes: 100,
      min_disk_free_per_mille: 100,
      ..Default::default()
    };
    let sample = NodePressure {
      disk_total_bytes: Some(1000),
      disk_free_bytes: Some(300),
      ..Default::default()
    };
    assert!(sample.accepts(&policy, 200));
    assert!(!sample.accepts(&policy, 201));
    assert!(!NodePressure::default().accepts(&policy, 0));
    assert_eq!(
      parse_disk_space(
        "Filesystem 1024-blocks Used Available Capacity Mounted\n/dev/disk 1000 600 400 60% /db\n"
      ),
      Some((1_024_000, 409_600))
    );
  }

  #[test]
  fn small_hot_shards_trigger_without_a_byte_or_key_threshold() {
    let policy = SchedulingPolicy {
      hot_key_qps_limit: 10,
      ..Default::default()
    };
    let activity = Activity {
      hot_key_qps_milli: 10_000,
      observed_millis: 1000,
      observation_count: 32,
      ..Default::default()
    };
    assert_eq!(activity.pressure(&policy), 1_000_000);
    assert_eq!(activity.pressure(&SchedulingPolicy::default()), 0);
  }

  #[test]
  fn raft_pressure_thresholds_are_disabled_by_default_and_unknown_fails_closed() {
    let mut sample = NodePressure::default();
    assert!(sample.accepts(&SchedulingPolicy::default(), 0));
    let policies = [
      SchedulingPolicy {
        max_raft_log_growth_per_sec: 10,
        ..Default::default()
      },
      SchedulingPolicy {
        max_recent_leader_changes: 10,
        ..Default::default()
      },
      SchedulingPolicy {
        max_recent_leaderless_events: 10,
        ..Default::default()
      },
    ];
    for policy in &policies {
      assert!(!sample.accepts(policy, 0));
    }
    for observed in [0, 9, 10, 11] {
      sample.raft.log_growth_per_sec = Some(observed);
      sample.raft.recent_leader_changes = Some(observed);
      sample.raft.recent_leaderless_events = Some(observed);
      for policy in &policies {
        assert_eq!(sample.accepts(policy, 0), observed < 10);
      }
    }
    let disk_policy = SchedulingPolicy {
      max_raft_log_growth_per_sec: 10,
      min_disk_free_bytes: 100,
      ..Default::default()
    };
    sample.raft.log_growth_per_sec = Some(1);
    assert!(!sample.accepts(&disk_policy, 0));
    sample.disk_total_bytes = Some(1000);
    sample.disk_free_bytes = Some(200);
    assert!(sample.accepts(&disk_policy, 100));
    assert!(!sample.accepts(&disk_policy, 101));
  }

  #[test]
  fn raft_pressure_ranking_preserves_disk_and_compaction_priority() {
    let mut low = NodePressure {
      disk_total_bytes: Some(1000),
      disk_free_bytes: Some(800),
      pending_compaction_bytes: 10,
      ..Default::default()
    };
    low.raft.leader_count = Some(1);
    low.raft.log_growth_per_sec = Some(1);
    let mut high = low.clone();
    high.raft.leader_count = Some(2);
    assert!(low.rank() < high.rank());
    high.raft.leader_count = Some(1);
    high.raft.log_growth_per_sec = Some(8);
    assert!(low.rank() < high.rank());
    high.pending_compaction_bytes = 9;
    high.raft.leader_count = None;
    high.raft.log_growth_per_sec = None;
    assert!(high.rank() < low.rank());
    high.disk_free_bytes = Some(799);
    high.pending_compaction_bytes = 0;
    high.raft.leader_count = Some(0);
    high.raft.log_growth_per_sec = Some(0);
    assert!(low.rank() < high.rank());
    low.pending_compaction_bytes = u64::MAX;
    assert!(low.rank() < high.rank());
    assert!(low.rank() < NodePressure::default().rank());
  }

  #[test]
  fn raft_pressure_legacy_node_payload_keeps_diagnostics_unknown() {
    let legacy: NodePressure = sonic_rs::from_str(
      r#"{"disk_total_bytes":1000,"disk_free_bytes":500,"pending_compaction_bytes":0}"#,
    )
    .unwrap();
    assert_eq!(legacy.raft.leader_count, None);
    assert_eq!(legacy.raft.log_growth_per_sec, None);
    assert_eq!(legacy.raft.recent_leader_changes, None);
    assert_eq!(legacy.raft.recent_leaderless_events, None);
    assert!(legacy.accepts(&SchedulingPolicy::default(), 0));
    assert!(!legacy.accepts(
      &SchedulingPolicy {
        max_recent_leader_changes: 1,
        ..Default::default()
      },
      0,
    ));
  }
}
