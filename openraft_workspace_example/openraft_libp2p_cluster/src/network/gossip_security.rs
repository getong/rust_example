//! Gossip authorization is independent of address discovery and of the
//! gossip membership cache. Node and member announcements expire after two
//! minutes, permit thirty seconds of clock skew and reject zero timestamps.
//! Replay watermarks are bounded, scoped by publisher/topic/group, and kept
//! until the corresponding signed timestamp can no longer be accepted.
//! Chat requires an explicit local topic grant. Wasm requires a topic grant
//! or current local Raft membership. Unknown topics, including task gossip,
//! are rejected. This policy does not authorize request-response task RPCs.

use std::{
  collections::{HashMap, HashSet},
  sync::Arc,
  time::{SystemTime, UNIX_EPOCH},
};

use futures::{FutureExt, future::BoxFuture};
use libp2p::PeerId;
use openraft::async_runtime::WatchReceiver;
use tokio::sync::Semaphore;

use crate::{
  GroupRegistry, NodeId,
  network::{
    rpc::{RaftRpcOp, RaftRpcRequest, RaftRpcResponse},
    transport::{GossipMembership, Libp2pNetworkFactory},
  },
  proto::raft_kv::MembershipAnnouncement,
  typ::RaftMetrics,
};

pub(crate) const MAX_ANNOUNCEMENT_BYTES: usize = 64 * 1024;
pub(crate) const MAX_INVENTORY_MODULES: usize = 256;
pub(crate) const MAX_AGE_MS: i64 = 120_000;
pub(crate) const MAX_FUTURE_MS: i64 = 30_000;
const MAX_REPLAY_ENTRIES: usize = 8192;

pub(crate) fn unix_ms() -> i64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
    .unwrap_or_default()
}

pub(crate) fn fresh(timestamp: i64, now: i64) -> bool {
  timestamp > 0
    && timestamp >= now.saturating_sub(MAX_AGE_MS)
    && timestamp <= now.saturating_add(MAX_FUTURE_MS)
}

pub(crate) fn reject(reason: &'static str) {
  metrics::counter!("gossip_reject_total", "reason" => reason).increment(1);
  tracing::debug!(reason, "gossip rejected");
}

pub(crate) fn group_member(registry: &GroupRegistry, group_id: &str, peer: &PeerId) -> bool {
  let Some(group) = registry.get(group_id) else {
    return false;
  };
  group
    .raft
    .metrics()
    .borrow_watched()
    .membership_config
    .membership()
    .get_node(&NodeId::from(*peer))
    .is_some()
}

pub(crate) fn cluster_peer(
  network: &Libp2pNetworkFactory,
  registry: &GroupRegistry,
  peer: &PeerId,
) -> bool {
  network.is_trusted_gossip_peer(peer) || current_cluster_member(registry, peer)
}

pub(crate) fn current_cluster_member(registry: &GroupRegistry, peer: &PeerId) -> bool {
  registry.all().is_some_and(|groups| {
    groups
      .keys()
      .any(|group_id| group_member(registry, group_id, peer))
  })
}

pub(crate) struct GossipSecurity {
  latest: HashMap<(PeerId, &'static str, String), i64>,
  next_prune_ms: i64,
  pub(crate) membership_checks: Arc<Semaphore>,
}

impl Default for GossipSecurity {
  fn default() -> Self {
    Self {
      latest: HashMap::new(),
      next_prune_ms: 0,
      membership_checks: Arc::new(Semaphore::new(16)),
    }
  }
}

impl GossipSecurity {
  pub(crate) fn admit(
    &mut self,
    peer: PeerId,
    topic: &'static str,
    timestamp: i64,
    now: i64,
  ) -> bool {
    self.admit_scoped(peer, topic, "", timestamp, now)
  }

  pub(crate) fn admit_scoped(
    &mut self,
    peer: PeerId,
    topic: &'static str,
    scope: &str,
    timestamp: i64,
    now: i64,
  ) -> bool {
    if !fresh(timestamp, now) {
      reject("timestamp");
      return false;
    }
    if now >= self.next_prune_ms {
      self.latest.retain(|_, latest| fresh(*latest, now));
      self.next_prune_ms = now.saturating_add(1000);
    }
    let key = (peer, topic, scope.to_owned());
    if self
      .latest
      .get(&key)
      .is_some_and(|latest| *latest >= timestamp)
    {
      reject("replay");
      return false;
    }
    if !self.latest.contains_key(&key) && self.latest.len() >= MAX_REPLAY_ENTRIES {
      reject("replay_capacity");
      return false;
    }
    self.latest.insert(key, timestamp);
    true
  }
}

fn membership_source_allows(
  network: &Libp2pNetworkFactory,
  registry: &GroupRegistry,
  group_id: &str,
  peer: &PeerId,
) -> bool {
  let node_id = NodeId::from(*peer);
  if let Some(group) = registry.get(group_id) {
    let metrics = group.raft.metrics().borrow_watched().clone();
    return metrics.current_leader.as_ref() == Some(&node_id)
      && metrics
        .membership_config
        .membership()
        .voter_ids()
        .any(|id| id == node_id);
  }
  if registry.layout().is_some() {
    return registry.shard_topology().is_some_and(|topology| {
      topology
        .groups
        .get(group_id)
        .is_some_and(|group| group.replicas.contains_key(&node_id))
    });
  }
  network.is_trusted_gossip_peer(peer) && crate::groups::all().iter().any(|known| known == group_id)
}

fn membership_matches(
  metrics: &RaftMetrics,
  source: PeerId,
  announcement: &MembershipAnnouncement,
) -> bool {
  let source_id = NodeId::from(source);
  let voters: HashSet<NodeId> = announcement.voter_ids.iter().map(NodeId::new).collect();
  let membership = metrics.membership_config.membership();
  metrics.running_state.is_ok()
    && metrics.state.is_leader()
    && metrics.id == source_id
    && metrics.current_leader.as_ref() == Some(&source_id)
    && membership.voter_ids().any(|id| id == source_id)
    && announcement.leader_id == source.to_string()
    && !announcement.group_id.is_empty()
    && voters.len() == announcement.voter_ids.len()
    && voters == membership.voter_ids().collect()
    && announcement.membership_log_index
      == metrics
        .membership_config
        .log_id()
        .as_ref()
        .map(|id| id.index())
        .unwrap_or_default()
}

pub(crate) fn verify_membership(
  network: Libp2pNetworkFactory,
  registry: GroupRegistry,
  source: PeerId,
  announcement: MembershipAnnouncement,
) -> BoxFuture<'static, ()> {
  async move {
    if !cluster_peer(&network, &registry, &source)
      || !membership_source_allows(&network, &registry, &announcement.group_id, &source)
    {
      reject("membership_role");
      return;
    }
    let result = network
      .request_authenticated_peer(
        source,
        RaftRpcRequest {
          group_id: announcement.group_id.clone(),
          op: RaftRpcOp::GetMetrics,
        },
      )
      .await;
    let Ok(RaftRpcResponse::GetMetrics(metrics)) = result else {
      reject("leader_probe");
      return;
    };
    if !fresh(announcement.ts_unix_ms, unix_ms())
      || !cluster_peer(&network, &registry, &source)
      || !membership_source_allows(&network, &registry, &announcement.group_id, &source)
      || !membership_matches(&metrics, source, &announcement)
    {
      reject("membership_view");
      return;
    }
    network.apply_gossip_membership(
      announcement.group_id,
      GossipMembership {
        voters: announcement
          .voter_ids
          .into_iter()
          .map(NodeId::new)
          .collect(),
        leader_id: NodeId::new(announcement.leader_id),
        log_index: announcement.membership_log_index,
      },
    );
  }
  .boxed()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn timestamp_boundaries_and_replays_are_conservative() {
    let now = 1_000_000;
    assert!(!fresh(0, now));
    assert!(!fresh(i64::MIN, now));
    assert!(!fresh(i64::MAX, now));
    assert!(fresh(now - MAX_AGE_MS, now));
    assert!(!fresh(now - MAX_AGE_MS - 1, now));
    assert!(fresh(now + MAX_FUTURE_MS, now));
    assert!(!fresh(now + MAX_FUTURE_MS + 1, now));
    let peer = PeerId::random();
    let mut guard = GossipSecurity::default();
    assert!(guard.admit(peer, "node", now, now));
    assert!(!guard.admit(peer, "node", now, now));
    assert!(!guard.admit(peer, "node", now - 1, now));
    assert!(guard.admit(peer, "wasm", now, now));
    assert!(guard.admit(peer, "node", now + 1, now));
    assert!(guard.admit_scoped(peer, "membership", "tasks", now, now));
    assert!(guard.admit_scoped(peer, "membership", "orders", now, now));
    assert!(!guard.admit_scoped(peer, "membership", "tasks", now, now));
  }

  #[test]
  fn replay_capacity_cannot_evict_a_still_valid_message() {
    let now = 1_000_000;
    let first = PeerId::random();
    let mut guard = GossipSecurity::default();
    assert!(guard.admit(first, "node", now, now));
    for _ in 1 .. MAX_REPLAY_ENTRIES {
      assert!(guard.admit(PeerId::random(), "node", now, now));
    }
    assert!(!guard.admit(PeerId::random(), "node", now, now));
    assert!(!guard.admit(first, "node", now, now));
    let later = now + MAX_AGE_MS + 1;
    assert!(!guard.admit(first, "node", now, later));
    assert!(guard.admit(first, "node", later, later));
    assert_eq!(guard.latest.len(), 1);
  }
}
