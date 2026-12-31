use std::{
  collections::{BTreeMap, BTreeSet, VecDeque},
  sync::{Arc, Mutex, OnceLock, Weak},
  time::{Duration, Instant},
};

use openraft::async_runtime::WatchReceiver;
use serde::{Deserialize, Serialize};

use crate::{GroupHandleMap, GroupId, GroupRegistry, NodeId};

const MAX_GROUPS: usize = 4096;
const WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct RaftDiagnostics {
  pub log_growth_per_sec: Option<u64>,
  pub leader_count: Option<u64>,
  pub recent_leader_changes: Option<u64>,
  pub recent_leaderless_events: Option<u64>,
  pub observed_groups: usize,
  pub observation_window_ms: u64,
}

struct Observation {
  group: GroupId,
  node: NodeId,
  last_log_index: Option<u64>,
  leader: Option<NodeId>,
  local_is_leader: bool,
}

struct EventBucket {
  second: u64,
  leader_changes: u64,
  leaderless_events: u64,
}

struct GroupSample {
  owner: Weak<arc_swap::ArcSwap<GroupHandleMap>>,
  first_seen: Duration,
  last_seen: Duration,
  last_log_index: Option<u64>,
  leader: Option<NodeId>,
  last_known_leader: Option<NodeId>,
  events: VecDeque<EventBucket>,
}

impl GroupSample {
  fn observe(&mut self, now: Duration, observation: &Observation) -> Option<u64> {
    let elapsed = now.checked_sub(self.last_seen)?;
    let growth = self
      .last_log_index
      .zip(observation.last_log_index)
      .and_then(|(previous, current)| current.checked_sub(previous))
      .filter(|_| !elapsed.is_zero())
      .map(|delta| {
        (u128::from(delta).saturating_mul(1_000_000_000) / elapsed.as_nanos())
          .min(u128::from(u64::MAX)) as u64
      });
    let second = now.as_secs();
    while self
      .events
      .front()
      .is_some_and(|bucket| second.saturating_sub(bucket.second) >= WINDOW.as_secs())
    {
      self.events.pop_front();
    }
    let leader_changed = observation.leader.as_ref().is_some_and(|leader| {
      self
        .last_known_leader
        .as_ref()
        .is_some_and(|previous| previous != leader)
    });
    let became_leaderless = self.leader.is_some() && observation.leader.is_none();
    if leader_changed || became_leaderless {
      if self
        .events
        .back()
        .is_none_or(|bucket| bucket.second != second)
      {
        self.events.push_back(EventBucket {
          second,
          leader_changes: 0,
          leaderless_events: 0,
        });
      }
      if let Some(bucket) = self.events.back_mut() {
        bucket.leader_changes = bucket
          .leader_changes
          .saturating_add(u64::from(leader_changed));
        bucket.leaderless_events = bucket
          .leaderless_events
          .saturating_add(u64::from(became_leaderless));
      }
    }
    self.last_seen = now;
    self.last_log_index = observation.last_log_index;
    self.leader = observation.leader.clone();
    if observation.leader.is_some() {
      self.last_known_leader = observation.leader.clone();
    }
    growth
  }
}

#[derive(Default)]
struct Sampler {
  groups: BTreeMap<(usize, NodeId, GroupId), GroupSample>,
}

impl Sampler {
  fn sample(
    &mut self,
    registry: &GroupRegistry,
    now: Duration,
    observations: &[Observation],
    complete: bool,
  ) -> RaftDiagnostics {
    let registry_id = Arc::as_ptr(&registry.groups) as usize;
    let present: BTreeSet<_> = observations
      .iter()
      .map(|observation| (observation.node.clone(), observation.group.clone()))
      .collect();
    self.groups.retain(|(owner, node, group), sample| {
      sample.owner.strong_count() > 0
        && now
          .checked_sub(sample.last_seen)
          .is_some_and(|elapsed| elapsed < WINDOW)
        && (*owner != registry_id || present.contains(&(node.clone(), group.clone())))
    });
    let mut result = RaftDiagnostics {
      log_growth_per_sec: complete.then_some(0),
      leader_count: complete.then_some(0),
      recent_leader_changes: complete.then_some(0),
      recent_leaderless_events: complete.then_some(0),
      observed_groups: observations.len(),
      observation_window_ms: if observations.is_empty() { 0 } else { 60_000 },
    };
    for observation in observations {
      if observation.local_is_leader {
        result.leader_count = result.leader_count.map(|count| count.saturating_add(1));
      }
      let key = (
        registry_id,
        observation.node.clone(),
        observation.group.clone(),
      );
      if let Some(previous) = self.groups.get_mut(&key) {
        result.log_growth_per_sec = result
          .log_growth_per_sec
          .zip(previous.observe(now, observation))
          .map(|(total, growth)| total.saturating_add(growth));
        for bucket in &previous.events {
          result.recent_leader_changes = result
            .recent_leader_changes
            .map(|total| total.saturating_add(bucket.leader_changes));
          result.recent_leaderless_events = result
            .recent_leaderless_events
            .map(|total| total.saturating_add(bucket.leaderless_events));
        }
        result.observation_window_ms = result.observation_window_ms.min(
          now
            .saturating_sub(previous.first_seen)
            .min(WINDOW)
            .as_millis() as u64,
        );
      } else {
        result.log_growth_per_sec = None;
        result.recent_leader_changes = None;
        result.recent_leaderless_events = None;
        result.observation_window_ms = 0;
        if self.groups.len() < MAX_GROUPS {
          self.groups.insert(
            key,
            GroupSample {
              owner: Arc::downgrade(&registry.groups),
              first_seen: now,
              last_seen: now,
              last_log_index: observation.last_log_index,
              leader: observation.leader.clone(),
              last_known_leader: observation.leader.clone(),
              events: VecDeque::new(),
            },
          );
        }
      }
    }
    result
  }
}

pub(super) fn sample(registry: &GroupRegistry) -> RaftDiagnostics {
  static SAMPLER: OnceLock<(Instant, Mutex<Sampler>)> = OnceLock::new();
  let (origin, sampler) = SAMPLER.get_or_init(|| (Instant::now(), Mutex::new(Sampler::default())));
  let mut observations = Vec::new();
  let mut complete = true;
  if let Some(groups) = registry.all() {
    complete = groups.len() <= MAX_GROUPS;
    observations.reserve(groups.len().min(MAX_GROUPS));
    for (group, handle) in groups.iter().take(MAX_GROUPS) {
      let metrics = handle.raft.metrics();
      let metrics = metrics.borrow_watched();
      observations.push(Observation {
        group: group.clone(),
        node: metrics.id.clone(),
        last_log_index: metrics.last_log_index,
        leader: metrics.current_leader.clone(),
        local_is_leader: metrics.state.is_leader(),
      });
    }
  }
  match sampler.lock() {
    Ok(mut sampler) => sampler.sample(registry, origin.elapsed(), &observations, complete),
    Err(_) => RaftDiagnostics::default(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn observation(group: &str, node: &str, index: Option<u64>, leader: Option<&str>) -> Observation {
    Observation {
      group: GroupId::from(group),
      node: NodeId::new(node.to_string()),
      last_log_index: index,
      leader: leader.map(|leader| NodeId::new(leader.to_string())),
      local_is_leader: leader == Some(node),
    }
  }

  #[test]
  fn raft_pressure_stale_current_leader_does_not_count_as_local_leader() {
    let registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    sampler.sample(
      &registry,
      Duration::ZERO,
      &[observation("users", "local", Some(10), Some("local"))],
      true,
    );
    let mut stale = observation("users", "local", Some(11), Some("local"));
    stale.local_is_leader = false;
    let sample = sampler.sample(&registry, Duration::from_secs(1), &[stale], true);
    assert_eq!(sample.leader_count, Some(0));
    assert_eq!(sample.recent_leader_changes, Some(0));
    assert_eq!(sample.recent_leaderless_events, Some(0));
  }

  #[test]
  fn raft_pressure_initial_interval_reset_and_missing_log() {
    let registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    let first = sampler.sample(
      &registry,
      Duration::ZERO,
      &[observation("users", "local", Some(10), Some("local"))],
      true,
    );
    assert_eq!(first.log_growth_per_sec, None);
    assert_eq!(first.recent_leader_changes, None);
    assert_eq!(first.leader_count, Some(1));
    let second = sampler.sample(
      &registry,
      Duration::from_millis(2500),
      &[observation("users", "local", Some(20), Some("local"))],
      true,
    );
    assert_eq!(second.log_growth_per_sec, Some(4));
    assert_eq!(second.observation_window_ms, 2500);
    let reset = sampler.sample(
      &registry,
      Duration::from_secs(3),
      &[observation("users", "local", Some(2), Some("local"))],
      true,
    );
    assert_eq!(reset.log_growth_per_sec, None);
    let recovered = sampler.sample(
      &registry,
      Duration::from_secs(4),
      &[observation("users", "local", Some(5), Some("local"))],
      true,
    );
    assert_eq!(recovered.log_growth_per_sec, Some(3));
    let missing = sampler.sample(
      &registry,
      Duration::from_secs(5),
      &[observation("users", "local", None, Some("local"))],
      true,
    );
    assert_eq!(missing.log_growth_per_sec, None);
  }

  #[test]
  fn raft_pressure_counts_observed_transitions_and_expires_the_window() {
    let registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    for (second, leader) in [(0, Some("local")), (1, None), (2, None)] {
      let sample = sampler.sample(
        &registry,
        Duration::from_secs(second),
        &[observation("users", "local", Some(second), leader)],
        true,
      );
      assert_eq!(sample.leader_count, Some(u64::from(second == 0)));
      if second > 0 {
        assert_eq!(sample.recent_leaderless_events, Some(1));
      }
    }
    let changed = sampler.sample(
      &registry,
      Duration::from_secs(3),
      &[observation("users", "local", Some(3), Some("remote"))],
      true,
    );
    assert_eq!(changed.recent_leader_changes, Some(1));
    assert_eq!(changed.recent_leaderless_events, Some(1));
    assert_eq!(changed.leader_count, Some(0));
    for second in [30, 59, 63] {
      let sample = sampler.sample(
        &registry,
        Duration::from_secs(second),
        &[observation("users", "local", Some(second), Some("remote"))],
        true,
      );
      if second == 63 {
        assert_eq!(sample.recent_leader_changes, Some(0));
        assert_eq!(sample.recent_leaderless_events, Some(0));
        assert_eq!(sample.observation_window_ms, 60_000);
      }
    }
  }

  #[test]
  fn raft_pressure_registry_and_node_isolation_and_retirement() {
    let first_registry = GroupRegistry::new();
    let second_registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    let original = observation("users", "first", Some(100), Some("first"));
    sampler.sample(&first_registry, Duration::ZERO, &[original], true);
    let different_registry = sampler.sample(
      &second_registry,
      Duration::from_secs(1),
      &[observation("users", "first", Some(200), Some("first"))],
      true,
    );
    assert_eq!(different_registry.log_growth_per_sec, None);
    let cloned_registry = sampler.sample(
      &first_registry.clone(),
      Duration::from_secs(1),
      &[observation("users", "first", Some(110), Some("first"))],
      true,
    );
    assert_eq!(cloned_registry.log_growth_per_sec, Some(10));
    let different_node = sampler.sample(
      &first_registry,
      Duration::from_secs(2),
      &[observation("users", "second", Some(200), Some("second"))],
      true,
    );
    assert_eq!(different_node.log_growth_per_sec, None);
    let retired = sampler.sample(&first_registry, Duration::from_secs(3), &[], true);
    assert_eq!(retired.leader_count, Some(0));
    assert_eq!(sampler.groups.len(), 1);
    drop(second_registry);
    sampler.sample(&first_registry, Duration::from_secs(4), &[], true);
    assert!(sampler.groups.is_empty());
  }

  #[test]
  fn raft_pressure_capacity_and_stale_samples_fail_closed() {
    let registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    let observations: Vec<_> = (0 .. MAX_GROUPS)
      .map(|index| observation(&format!("group-{index}"), "local", Some(0), None))
      .collect();
    sampler.sample(&registry, Duration::ZERO, &observations, true);
    assert_eq!(sampler.groups.len(), MAX_GROUPS);
    let other_registry = GroupRegistry::new();
    let denied = sampler.sample(
      &other_registry,
      Duration::from_secs(1),
      &[observation("extra", "other", Some(1), None)],
      true,
    );
    assert_eq!(denied.log_growth_per_sec, None);
    assert_eq!(denied.recent_leaderless_events, None);
    assert_eq!(sampler.groups.len(), MAX_GROUPS);
    let incomplete = sampler.sample(&registry, Duration::from_secs(2), &observations, false);
    assert_eq!(incomplete.leader_count, None);
    assert_eq!(incomplete.log_growth_per_sec, None);
    let expired = sampler.sample(
      &other_registry,
      Duration::from_secs(62),
      &[observation("extra", "other", Some(62), None)],
      true,
    );
    assert_eq!(expired.log_growth_per_sec, None);
    assert_eq!(sampler.groups.len(), 1);
    let recovered = sampler.sample(
      &other_registry,
      Duration::from_secs(63),
      &[observation("extra", "other", Some(63), None)],
      true,
    );
    assert_eq!(recovered.log_growth_per_sec, Some(1));
  }

  #[test]
  fn raft_pressure_aggregates_groups_and_bounds_event_buckets() {
    let registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    for second in 0 .. 120 {
      let leader = if second % 2 == 0 { Some("local") } else { None };
      let sample = sampler.sample(
        &registry,
        Duration::from_secs(second),
        &[
          observation("users", "local", Some(second * 2), leader),
          observation("orders", "local", Some(second * 3), Some("local")),
        ],
        true,
      );
      assert_eq!(sample.leader_count, Some(1 + u64::from(second % 2 == 0)));
      if second > 0 {
        assert_eq!(sample.log_growth_per_sec, Some(5));
        assert_eq!(sample.recent_leader_changes, Some(0));
      }
    }
    assert!(
      sampler
        .groups
        .values()
        .all(|group| group.events.len() <= 60)
    );
    let sample = sampler.sample(
      &registry,
      Duration::from_secs(119),
      &[
        observation("users", "local", Some(238), None),
        observation("orders", "local", Some(357), Some("local")),
      ],
      true,
    );
    assert_eq!(sample.log_growth_per_sec, None);
    assert_eq!(sample.recent_leaderless_events, Some(30));
  }

  #[test]
  fn raft_pressure_empty_registry_and_clock_reset() {
    let registry = GroupRegistry::new();
    let mut sampler = Sampler::default();
    let empty = sampler.sample(&registry, Duration::ZERO, &[], true);
    assert_eq!(empty.log_growth_per_sec, Some(0));
    assert_eq!(empty.recent_leader_changes, Some(0));
    assert_eq!(empty.recent_leaderless_events, Some(0));
    for second in [10, 9] {
      let initial = sampler.sample(
        &registry,
        Duration::from_secs(second),
        &[observation("users", "local", Some(second), None)],
        true,
      );
      assert_eq!(initial.log_growth_per_sec, None);
      assert_eq!(initial.recent_leader_changes, None);
      assert_eq!(initial.recent_leaderless_events, None);
    }
    let recovered = sampler.sample(
      &registry,
      Duration::from_secs(10),
      &[observation("users", "local", Some(10), Some("local"))],
      true,
    );
    assert_eq!(recovered.log_growth_per_sec, Some(1));
    assert_eq!(recovered.recent_leader_changes, Some(0));
    assert_eq!(recovered.recent_leaderless_events, Some(0));
  }
}
