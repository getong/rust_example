//! Gossipsub event handling: node announcements, chat messages, and the
//! openraft snapshot partial sync protocol.

use std::collections::HashMap;

use futures::FutureExt;
use libp2p::{Swarm, gossipsub};
use prost::Message;
use tokio::sync::mpsc;

use crate::{
  network::{
    gossip_security::{self, GossipSecurity, MAX_ANNOUNCEMENT_BYTES, cluster_peer, fresh, unix_ms},
    logging::redacted,
    openraft_sync::{
      OpenRaftSnapshotPartial, OpenRaftSyncState, SnapshotAvailableAnnouncement,
      available_topic_hash, group_id_string, sync_topic_hash,
    },
    swarm::{Behaviour, GOSSIP_TOPIC, MEMBERSHIP_TOPIC, NODE_ANNOUNCE_TOPIC, WASM_MODULES_TOPIC},
    transport::Libp2pNetworkFactory,
  },
  proto::raft_kv::{ChatMessage, MembershipAnnouncement, NodeAnnouncement},
};

/// Bounded queue between the swarm loop and the node-announce processor
/// task. Announcements are periodic and idempotent, so dropping the overflow
/// under a burst is safe — the next announce round re-delivers.
pub(crate) const NODE_ANNOUNCE_QUEUE: usize = 1024;
/// Max announcements the processor coalesces per round; duplicates from the
/// same node are folded into the newest one before touching address-book
/// locks.
const NODE_ANNOUNCE_BATCH: usize = 256;

pub(crate) fn node_announce_topic_hash() -> gossipsub::TopicHash {
  gossipsub::IdentTopic::new(NODE_ANNOUNCE_TOPIC).hash()
}

pub(crate) fn wasm_modules_topic_hash() -> gossipsub::TopicHash {
  gossipsub::IdentTopic::new(WASM_MODULES_TOPIC).hash()
}

pub(crate) fn membership_topic_hash() -> gossipsub::TopicHash {
  gossipsub::IdentTopic::new(MEMBERSHIP_TOPIC).hash()
}

/// Process node self-announcements queued by the swarm loop: (re)register
/// each sender in the local known-nodes address book and refresh its
/// liveness timestamp. This is what brings a node back into `known_nodes`
/// after it crashed, was pruned, and restarted — mdns re-discovery alone can
/// lag by minutes.
///
/// Announcements are drained in batches and deduplicated by node id (keeping
/// the newest) before touching the address-book locks, so a gossip burst —
/// e.g. right after a network partition heals — costs O(distinct nodes)
/// lock acquisitions, not O(messages). Ends when the swarm loop drops its
/// sender.
///
/// Registration only: announcements never trigger a dial. Every node hears
/// every announcement, so dialing here would have each node open connections
/// to the whole cluster (O(N^2) connections in total).
pub(crate) async fn run_node_announce_processor(
  network: Libp2pNetworkFactory,
  registry: crate::GroupRegistry,
  mut announce_rx: mpsc::Receiver<(Option<libp2p::PeerId>, Vec<u8>)>,
) {
  let mut raw = Vec::with_capacity(NODE_ANNOUNCE_BATCH);
  let mut latest: HashMap<String, NodeAnnouncement> = HashMap::new();
  loop {
    if announce_rx.recv_many(&mut raw, NODE_ANNOUNCE_BATCH).await == 0 {
      return;
    }
    for (source, data) in raw.drain(..) {
      match NodeAnnouncement::decode(data.as_slice()) {
        Ok(announcement) => {
          if !source.is_some_and(|peer| {
            announcement.node_id == peer.to_string() && cluster_peer(&network, &registry, &peer)
          }) || !fresh(announcement.ts_unix_ms, unix_ms())
          {
            gossip_security::reject("node_processor_identity");
            continue;
          }
          latest.insert(announcement.node_id.clone(), announcement);
        }
        Err(err) => {
          tracing::debug!(error = redacted(&err), "invalid node announcement message");
        }
      }
    }
    for (_, announcement) in latest.drain() {
      if let Err(err) = network
        .register_node_announcement(announcement.clone())
        .await
      {
        tracing::debug!(
          node_id = %announcement.node_id,
          addr = redacted(&announcement.addr),
          error = redacted(&err),
          "failed to register announced node"
        );
      }
    }
  }
}

/// React to a "snapshot available" announcement: when the referenced
/// snapshot is unknown or incomplete locally, publish our (possibly empty)
/// partial on the sync topic. That advertises our need bitmap to mesh peers,
/// which respond by pushing the parts we lack — the pull half of the
/// otherwise push-only partial sync.
fn handle_snapshot_available(
  swarm: &mut Swarm<Behaviour>,
  openraft_sync: &mut OpenRaftSyncState,
  registry: &crate::GroupRegistry,
  peer_id: libp2p::PeerId,
  data: &[u8],
) {
  let announcement = match SnapshotAvailableAnnouncement::decode(data) {
    Ok(announcement) => announcement,
    Err(err) => {
      tracing::debug!(peer = %peer_id, error = redacted(&err), "invalid snapshot-available announcement");
      return;
    }
  };

  if !OpenRaftSnapshotPartial::authorized_metadata(
    &announcement.group_id,
    &announcement.metadata,
    registry,
    &peer_id,
  ) {
    gossip_security::reject("snapshot_available_member");
    return;
  }

  if !OpenRaftSnapshotPartial::should_receive(&announcement.metadata, registry) {
    return;
  }
  match openraft_sync.handle_available_announcement(&announcement) {
    Ok(Some(partial)) => {
      tracing::debug!(
        peer = %peer_id,
        group = %partial.raft_group_id,
        snapshot_id = %partial.snapshot_id,
        parts = partial.present_parts(),
        total_parts = partial.total_parts(),
        "snapshot-available announcement for missing snapshot; requesting parts"
      );
      if let Err(err) = swarm
        .behaviour_mut()
        .gossipsub
        .publish_partial(sync_topic_hash(), partial)
      {
        tracing::debug!(
          error = redacted(&err),
          "advertise need bitmap for announced snapshot failed"
        );
      }
    }
    Ok(None) => {}
    Err(err) => {
      tracing::debug!(
        peer = %peer_id,
        error = redacted(&err),
        "snapshot-available announcement rejected"
      );
    }
  }
}

pub(crate) fn handle_gossipsub_event(
  swarm: &mut Swarm<Behaviour>,
  network: &Libp2pNetworkFactory,
  announce_tx: &mpsc::Sender<(Option<libp2p::PeerId>, Vec<u8>)>,
  registry: &crate::GroupRegistry,
  openraft_sync: &mut OpenRaftSyncState,
  security: &mut GossipSecurity,
  event: gossipsub::Event,
) {
  match event {
    gossipsub::Event::Message {
      propagation_source,
      message_id,
      message,
    } => {
      let Some(source) = message.source else {
        gossip_security::reject("missing_source");
        return;
      };
      if message.data.len() > MAX_ANNOUNCEMENT_BYTES {
        gossip_security::reject("oversized");
        return;
      }
      if !cluster_peer(network, registry, &source) {
        gossip_security::reject("untrusted_publisher");
        return;
      }
      if message.topic == node_announce_topic_hash() {
        let Ok(announcement) = NodeAnnouncement::decode(message.data.as_slice()) else {
          gossip_security::reject("node_decode");
          return;
        };
        if announcement.node_id != source.to_string()
          || !security.admit(
            source,
            NODE_ANNOUNCE_TOPIC,
            announcement.ts_unix_ms,
            unix_ms(),
          )
        {
          gossip_security::reject("node_identity");
          return;
        }
        // Announce volume grows with cluster size (every node, every
        // announce interval) and registration takes address-book locks, so
        // hand it to the dedicated processor task: the swarm loop pays one
        // try_send per announcement, and a burst must not delay raft RPC
        // event handling. Overflow is dropped — announcements are periodic
        // and idempotent, the next round re-delivers.
        if announce_tx
          .try_send((message.source, message.data))
          .is_err()
        {
          tracing::debug!(
            peer = %propagation_source,
            "node announce queue full; dropping announcement"
          );
        }
        return;
      }

      if message.topic == available_topic_hash() {
        handle_snapshot_available(swarm, openraft_sync, registry, source, &message.data);
        return;
      }

      if message.topic == membership_topic_hash() {
        let Ok(announcement) = MembershipAnnouncement::decode(message.data.as_slice()) else {
          gossip_security::reject("membership_decode");
          return;
        };
        if announcement.leader_id != source.to_string()
          || announcement.group_id.is_empty()
          || announcement.group_id.len() > 256
          || announcement.voter_ids.len() > 1024
        {
          gossip_security::reject("membership_identity");
          return;
        }
        let Ok(permit) = security.membership_checks.clone().try_acquire_owned() else {
          gossip_security::reject("membership_busy");
          return;
        };
        if !security.admit_scoped(
          source,
          MEMBERSHIP_TOPIC,
          &announcement.group_id,
          announcement.ts_unix_ms,
          unix_ms(),
        ) {
          return;
        }
        let network = network.clone();
        let registry = registry.clone();
        tokio::spawn(
          async move {
            let _permit = permit;
            gossip_security::verify_membership(network, registry, source, announcement).await;
          }
          .boxed(),
        );
        return;
      }

      if message.topic == wasm_modules_topic_hash() {
        if !network.gossip_topic_permissions(&source).wasm_inventory
          && !gossip_security::current_cluster_member(registry, &source)
        {
          gossip_security::reject("wasm_role");
          return;
        }
        // Decode here (cheap, no locks) and hand off to the wasm sync
        // service through its broadcast channel; downloads never run on
        // the swarm loop.
        match sonic_rs::from_slice::<crate::wasm_sync::WasmInventoryAnnouncement>(&message.data) {
          Ok(announcement)
            if announcement.valid_for(&source)
              && security.admit(
                source,
                WASM_MODULES_TOPIC,
                announcement.ts_unix_ms,
                unix_ms(),
              ) =>
          {
            crate::wasm_sync::notify_announcement(announcement)
          }
          _ => gossip_security::reject("wasm_inventory"),
        }
        return;
      }

      if message.topic != gossipsub::IdentTopic::new(GOSSIP_TOPIC).hash() {
        gossip_security::reject("unknown_topic");
        return;
      }
      if !network.gossip_topic_permissions(&source).chat {
        gossip_security::reject("chat_role");
        return;
      }
      match ChatMessage::decode(message.data.as_slice()) {
        Ok(chat) => {
          if !security.admit(source, GOSSIP_TOPIC, chat.ts_unix_ms, unix_ms()) {
            gossip_security::reject("chat_identity");
            return;
          }
          tracing::info!(
            peer = %source,
            message_id = %message_id,
            text = redacted(&chat.text),
            ts = chat.ts_unix_ms,
            "chat message"
          );
        }
        Err(err) => {
          tracing::info!(
            peer = %propagation_source,
            message_id = %message_id,
            len = message.data.len(),
            error = redacted(&err),
            "gossipsub message (decode failed)"
          );
        }
      }
    }
    gossipsub::Event::Partial {
      topic_hash,
      peer_id,
      group_id,
      message,
      metadata,
    } => {
      if topic_hash != sync_topic_hash() {
        tracing::debug!(peer = %peer_id, "partial message on unknown topic");
        return;
      }

      let Some(metadata) = metadata else {
        tracing::warn!(peer = %peer_id, group = %group_id_string(&group_id), "openraft snapshot partial missing metadata");
        swarm
          .behaviour_mut()
          .gossipsub
          .report_invalid_partial(peer_id, &topic_hash);
        return;
      };

      if !OpenRaftSnapshotPartial::authorized_metadata(&group_id, &metadata, registry, &peer_id) {
        gossip_security::reject("snapshot_member");
        swarm
          .behaviour_mut()
          .gossipsub
          .report_invalid_partial(peer_id, &topic_hash);
        return;
      }

      if !OpenRaftSnapshotPartial::should_receive(&metadata, registry) {
        return;
      }
      let update =
        match openraft_sync.handle_partial(group_id.clone(), &metadata, message.as_deref()) {
          Ok(update) => update,
          Err(err) => {
            tracing::warn!(
              peer = %peer_id,
              group = %group_id_string(&group_id),
              error = redacted(&err),
              "invalid openraft snapshot partial"
            );
            swarm
              .behaviour_mut()
              .gossipsub
              .report_invalid_partial(peer_id, &topic_hash);
            return;
          }
        };

      if update.should_republish
        && let Err(err) = swarm
          .behaviour_mut()
          .gossipsub
          .publish_partial(topic_hash.clone(), update.partial.clone())
      {
        tracing::debug!(
          error = redacted(&err),
          "republish openraft snapshot partial failed"
        );
      }

      if update.first_complete {
        // Installing a snapshot feeds it through the raft state machine and
        // can take seconds; run it off-loop so swarm event processing (raft
        // RPCs included) is not stalled behind it.
        let partial = update.partial;
        let registry = registry.clone();
        tokio::spawn(
          async move {
            if !gossip_security::group_member(&registry, &partial.raft_group_id, &peer_id) {
              gossip_security::reject("snapshot_install_member");
              return;
            }
            let raft_group_id = partial.raft_group_id.clone();
            let snapshot_id = partial.snapshot_id.clone();
            match partial.install(&registry, peer_id).boxed().await {
              Ok(Some(resp)) => {
                tracing::info!(
                  peer = %peer_id,
                  group = %raft_group_id,
                  snapshot_id = %snapshot_id,
                  response = redacted(&resp),
                  "installed openraft snapshot from gossipsub partial sync"
                );
              }
              Ok(None) => {
                tracing::debug!(
                  peer = %peer_id,
                  group = %raft_group_id,
                  snapshot_id = %snapshot_id,
                  "skipped gossipsub snapshot install (leader or already up to date)"
                );
              }
              Err(err) => {
                tracing::warn!(
                  peer = %peer_id,
                  group = %raft_group_id,
                  snapshot_id = %snapshot_id,
                  error = redacted(&err),
                  "failed to install openraft snapshot from gossipsub partial sync"
                );
              }
            }
          }
          .boxed(),
        );
      } else {
        tracing::debug!(
          peer = %peer_id,
          group = %update.partial.raft_group_id,
          snapshot_id = %update.partial.snapshot_id,
          partial_group = %group_id_string(&update.partial.group_id),
          parts = update.partial.present_parts(),
          total_parts = update.partial.total_parts(),
          "received openraft snapshot partial"
        );
      }
    }
    gossipsub::Event::Subscribed {
      peer_id,
      topic,
      supports_partial,
      ..
    } => {
      if topic != sync_topic_hash() || !supports_partial {
        tracing::debug!(peer = %peer_id, "gossipsub subscription received");
        return;
      }

      let known_snapshots = openraft_sync.known_partials();
      for partial in known_snapshots {
        if !gossip_security::group_member(registry, &partial.raft_group_id, &peer_id) {
          continue;
        }
        if let Err(err) = swarm
          .behaviour_mut()
          .gossipsub
          .publish_partial(topic.clone(), partial)
        {
          tracing::debug!(
            peer = %peer_id,
            error = redacted(&err),
            "advertise known openraft snapshot partial failed"
          );
        }
      }
    }
    _ => {
      tracing::debug!("gossipsub control event received");
    }
  }
}

#[cfg(test)]
mod tests {
  use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
  };

  use libp2p::{
    PeerId, StreamProtocol, Transport,
    core::{muxing::StreamMuxerBox, transport::dummy::DummyTransport},
    identity, kad, mdns, ping, request_response,
  };

  use super::*;
  use crate::{
    NodeId,
    network::{
      proto_codec::UnifiedCodec,
      rpc::{RaftRpcResponse, UnifiedRpcResponse},
      swarm::{
        Command, KvClient, Libp2pClient, SqliteSyncClient, TaskRpcClient, WasmSyncClient,
        build_gossipsub_config,
      },
      transport::GossipTopicPermissions,
    },
    wasm_sync::WasmInventoryAnnouncement,
  };

  struct Fixture {
    swarm: Swarm<Behaviour>,
    network: Libp2pNetworkFactory,
    commands: mpsc::Receiver<Command>,
    announce_tx: mpsc::Sender<(Option<PeerId>, Vec<u8>)>,
    announcements: mpsc::Receiver<(Option<PeerId>, Vec<u8>)>,
    registry: crate::GroupRegistry,
    snapshots: OpenRaftSyncState,
    security: GossipSecurity,
  }

  impl Fixture {
    fn new() -> Self {
      let key = identity::Keypair::generate_ed25519();
      let local = PeerId::from(key.public());
      let behaviour = Behaviour {
        rpc: request_response::Behaviour::with_codec(
          UnifiedCodec::default(),
          [(
            StreamProtocol::new("/security-test/1"),
            request_response::ProtocolSupport::Full,
          )],
          request_response::Config::default(),
        ),
        gossipsub: gossipsub::Behaviour::new(
          gossipsub::MessageAuthenticity::Signed(key),
          build_gossipsub_config().unwrap(),
        )
        .unwrap(),
        ping: ping::Behaviour::default(),
        mdns: mdns::tokio::Behaviour::new(mdns::Config::default(), local).unwrap(),
        kad: kad::Behaviour::new(local, kad::store::MemoryStore::new(local)),
      };
      let swarm = Swarm::new(
        DummyTransport::<(PeerId, StreamMuxerBox)>::new().boxed(),
        behaviour,
        local,
        libp2p::swarm::Config::with_tokio_executor(),
      );
      let (commands_tx, commands) = mpsc::channel(64);
      let timeout = Duration::from_secs(1);
      let network = Libp2pNetworkFactory::new(
        Libp2pClient::new(commands_tx.clone(), timeout),
        KvClient::new(commands_tx.clone(), timeout),
        SqliteSyncClient::new(commands_tx.clone(), timeout),
        TaskRpcClient::new(commands_tx.clone(), timeout),
        WasmSyncClient::new(commands_tx, timeout),
        local,
      );
      let (announce_tx, announcements) = mpsc::channel(2);
      Self {
        swarm,
        network,
        commands,
        announce_tx,
        announcements,
        registry: crate::GroupRegistry::new(),
        snapshots: OpenRaftSyncState::default(),
        security: GossipSecurity::default(),
      }
    }

    async fn trust(&self, source: PeerId) {
      self
        .network
        .register_trusted_node(
          NodeId::from(source),
          &format!("/ip4/127.0.0.1/tcp/4101/p2p/{source}"),
        )
        .await
        .unwrap();
    }

    async fn deliver(&mut self, source: Option<PeerId>, relay: PeerId, topic: &str, data: Vec<u8>) {
      handle_gossipsub_event(
        &mut self.swarm,
        &self.network,
        &self.announce_tx,
        &self.registry,
        &mut self.snapshots,
        &mut self.security,
        gossipsub::Event::Message {
          propagation_source: relay,
          message_id: gossipsub::MessageId::from(vec![1]),
          message: gossipsub::Message {
            source,
            data,
            sequence_number: Some(1),
            topic: gossipsub::IdentTopic::new(topic).hash(),
          },
        },
      );
    }

    async fn answer_probe(&mut self, source: PeerId, metrics: crate::typ::RaftMetrics) {
      loop {
        match tokio::time::timeout(Duration::from_secs(2), self.commands.recv())
          .await
          .unwrap()
          .unwrap()
        {
          Command::Dial { .. } => {}
          Command::EnsureConnection { peer, resp, .. } => {
            assert_eq!(peer, source);
            resp.send(Ok(())).unwrap();
          }
          Command::RpcRequest { peer, req, resp } => {
            assert_eq!(peer, source);
            assert!(matches!(
              req,
              crate::network::rpc::UnifiedRpcRequest::Raft(crate::network::rpc::RaftRpcRequest {
                op: crate::network::rpc::RaftRpcOp::GetMetrics,
                ..
              })
            ));
            resp
              .send(Ok(UnifiedRpcResponse::Raft(RaftRpcResponse::GetMetrics(
                metrics,
              ))))
              .unwrap();
            return;
          }
          _ => panic!("unexpected command"),
        }
      }
    }
  }

  fn node_announcement(source: PeerId, timestamp: i64) -> Vec<u8> {
    NodeAnnouncement {
      node_id: source.to_string(),
      addr: format!("/ip4/127.0.0.1/tcp/4101/p2p/{source}"),
      ts_unix_ms: timestamp,
      ..Default::default()
    }
    .encode_to_vec()
  }

  fn leader_metrics(source: PeerId) -> crate::typ::RaftMetrics {
    let node = NodeId::from(source);
    let mut metrics = crate::typ::RaftMetrics::new_initial(node.clone());
    metrics.state = openraft::ServerState::Leader;
    metrics.current_leader = Some(node.clone());
    metrics.membership_config = Arc::new(openraft::StoredMembership::new(
      None,
      openraft::Membership::new(
        vec![BTreeSet::from([node.clone()])],
        BTreeMap::from([(
          node,
          openraft::BasicNode {
            addr: format!("/ip4/127.0.0.1/tcp/4101/p2p/{source}"),
          },
        )]),
      )
      .expect("test membership"),
    ));
    metrics
  }

  #[tokio::test]
  async fn node_events_require_trust_signed_source_freshness_and_capacity() {
    let mut fixture = Fixture::new();
    let source = PeerId::random();
    let relay = PeerId::random();
    let now = unix_ms();
    fixture
      .network
      .register_node(
        NodeId::from(source),
        &format!("/ip4/127.0.0.1/tcp/4101/p2p/{source}"),
      )
      .await
      .unwrap();
    fixture
      .deliver(
        Some(source),
        relay,
        NODE_ANNOUNCE_TOPIC,
        node_announcement(source, now),
      )
      .await;
    assert!(fixture.announcements.try_recv().is_err());
    fixture.trust(source).await;
    fixture
      .deliver(
        None,
        source,
        NODE_ANNOUNCE_TOPIC,
        node_announcement(source, now),
      )
      .await;
    fixture
      .deliver(
        Some(source),
        relay,
        NODE_ANNOUNCE_TOPIC,
        node_announcement(relay, now),
      )
      .await;
    fixture
      .deliver(
        Some(source),
        relay,
        NODE_ANNOUNCE_TOPIC,
        node_announcement(source, now - 120_001),
      )
      .await;
    fixture
      .deliver(
        Some(source),
        relay,
        NODE_ANNOUNCE_TOPIC,
        node_announcement(source, now + 60_000),
      )
      .await;
    fixture
      .deliver(
        Some(source),
        relay,
        NODE_ANNOUNCE_TOPIC,
        vec![0; MAX_ANNOUNCEMENT_BYTES + 1],
      )
      .await;
    assert!(fixture.announcements.try_recv().is_err());
    let data = node_announcement(source, now);
    fixture
      .deliver(Some(source), relay, NODE_ANNOUNCE_TOPIC, data.clone())
      .await;
    fixture
      .deliver(Some(source), relay, NODE_ANNOUNCE_TOPIC, data.clone())
      .await;
    let (accepted_source, accepted_data) = fixture.announcements.try_recv().unwrap();
    assert_eq!(accepted_source, Some(source));
    assert_eq!(accepted_data, data);
    assert!(fixture.announcements.try_recv().is_err());
    for offset in 1 .. 10 {
      fixture
        .deliver(
          Some(source),
          relay,
          NODE_ANNOUNCE_TOPIC,
          node_announcement(source, now + offset),
        )
        .await;
    }
    assert_eq!(fixture.announcements.len(), 2);
  }

  #[tokio::test]
  async fn inventory_events_require_separate_role_identity_and_timestamp() {
    let mut fixture = Fixture::new();
    let source = PeerId::random();
    fixture.trust(source).await;
    let mut receiver = crate::wasm_sync::subscribe_announcements();
    let now = unix_ms();
    let mut inventory = WasmInventoryAnnouncement {
      node_id: source.to_string(),
      ts_unix_ms: now,
      modules: vec![],
    };
    fixture
      .deliver(
        Some(source),
        source,
        WASM_MODULES_TOPIC,
        sonic_rs::to_vec(&inventory).unwrap(),
      )
      .await;
    assert!(receiver.try_recv().is_err());
    fixture
      .network
      .set_gossip_topic_permissions(
        source,
        GossipTopicPermissions {
          chat: false,
          wasm_inventory: true,
        },
      )
      .unwrap();
    inventory.ts_unix_ms = 0;
    fixture
      .deliver(
        Some(source),
        source,
        WASM_MODULES_TOPIC,
        sonic_rs::to_vec(&inventory).unwrap(),
      )
      .await;
    inventory.ts_unix_ms = now;
    inventory.node_id = PeerId::random().to_string();
    fixture
      .deliver(
        Some(source),
        source,
        WASM_MODULES_TOPIC,
        sonic_rs::to_vec(&inventory).unwrap(),
      )
      .await;
    assert!(receiver.try_recv().is_err());
    inventory.node_id = source.to_string();
    let bytes = sonic_rs::to_vec(&inventory).unwrap();
    fixture
      .deliver(
        Some(source),
        PeerId::random(),
        WASM_MODULES_TOPIC,
        bytes.clone(),
      )
      .await;
    assert_eq!(receiver.try_recv().unwrap().node_id, source.to_string());
    fixture
      .deliver(Some(source), source, WASM_MODULES_TOPIC, bytes)
      .await;
    assert!(receiver.try_recv().is_err());
  }

  #[tokio::test]
  async fn membership_event_requires_live_leader_probe_and_matching_view() {
    let mut fixture = Fixture::new();
    let source = PeerId::random();
    let mut view = fixture.network.subscribe_gossip_membership();
    fixture.trust(source).await;
    let announcement = MembershipAnnouncement {
      group_id: "tasks".into(),
      leader_id: source.to_string(),
      voter_ids: vec![source.to_string()],
      membership_log_index: 0,
      ts_unix_ms: unix_ms(),
    };
    fixture
      .deliver(
        Some(source),
        PeerId::random(),
        MEMBERSHIP_TOPIC,
        announcement.encode_to_vec(),
      )
      .await;
    fixture.answer_probe(source, leader_metrics(source)).await;
    tokio::time::timeout(Duration::from_secs(2), view.changed())
      .await
      .unwrap()
      .unwrap();
    assert_eq!(
      view.borrow().get("tasks").unwrap().leader_id,
      NodeId::from(source)
    );
    fixture
      .deliver(
        Some(source),
        source,
        MEMBERSHIP_TOPIC,
        announcement.encode_to_vec(),
      )
      .await;
    assert!(fixture.commands.try_recv().is_err());

    let other = PeerId::random();
    fixture.trust(other).await;
    let announcement = MembershipAnnouncement {
      group_id: "orders".into(),
      leader_id: other.to_string(),
      voter_ids: vec![other.to_string()],
      membership_log_index: 0,
      ts_unix_ms: unix_ms(),
    };
    fixture
      .deliver(
        Some(other),
        source,
        MEMBERSHIP_TOPIC,
        announcement.encode_to_vec(),
      )
      .await;
    let mut metrics = leader_metrics(other);
    metrics.state = openraft::ServerState::Follower;
    fixture.answer_probe(other, metrics).await;
    tokio::task::yield_now().await;
    assert!(!view.borrow().contains_key("orders"));
  }

  #[derive(Clone)]
  struct LogCapture(Arc<Mutex<Vec<u8>>>);

  #[tokio::test]
  async fn snapshot_events_require_current_group_membership_even_for_configured_peers() {
    use libp2p::gossipsub::partial_messages::Partial;

    let mut fixture = Fixture::new();
    let local = *fixture.swarm.local_peer_id();
    let source = PeerId::random();
    fixture.trust(source).await;
    let directory = tempfile::tempdir().unwrap();
    let (log_store, state_machine, kv_data) =
      crate::store::open_store_for_group(directory.path(), "tasks")
        .await
        .unwrap();
    let raft = crate::Raft::new(
      NodeId::from(local),
      Arc::new(openraft::Config::default()),
      crate::network::multi_raft::MultiRaftNetworkFactory::new(
        fixture.network.clone(),
        "tasks".into(),
      ),
      log_store,
      state_machine,
    )
    .await
    .unwrap();
    raft
      .initialize(BTreeMap::from([(
        NodeId::from(local),
        openraft::BasicNode {
          addr: format!("/ip4/127.0.0.1/tcp/4101/p2p/{local}"),
        },
      )]))
      .await
      .unwrap();
    raft
      .wait(Some(Duration::from_secs(3)))
      .state(openraft::ServerState::Leader, "security test leader")
      .await
      .unwrap();
    fixture.registry.upsert_group(
      "tasks".into(),
      crate::GroupHandle::new(raft.clone(), kv_data),
    );
    let partial = OpenRaftSnapshotPartial::from_raft_group("tasks", &fixture.registry)
      .await
      .unwrap()
      .unwrap();
    let announcement = partial.available_announcement();
    fixture
      .deliver(
        Some(source),
        source,
        crate::network::openraft_sync::OPENRAFT_SYNC_AVAILABLE_TOPIC,
        announcement.encode().unwrap(),
      )
      .await;
    assert!(fixture.snapshots.known_partials().is_empty());
    fixture
      .deliver(
        Some(local),
        source,
        crate::network::openraft_sync::OPENRAFT_SYNC_AVAILABLE_TOPIC,
        announcement.encode().unwrap(),
      )
      .await;
    assert_eq!(fixture.snapshots.known_partials().len(), 1);
    let (body, _) = partial
      .partial_action_from_metadata(source, None)
      .unwrap()
      .send
      .unwrap();
    for peer_id in [source, local] {
      handle_gossipsub_event(
        &mut fixture.swarm,
        &fixture.network,
        &fixture.announce_tx,
        &fixture.registry,
        &mut fixture.snapshots,
        &mut fixture.security,
        gossipsub::Event::Partial {
          topic_hash: sync_topic_hash(),
          peer_id,
          group_id: announcement.group_id.clone(),
          message: Some(body.clone()),
          metadata: Some(announcement.metadata.clone()),
        },
      );
      assert_eq!(
        fixture.snapshots.known_partials()[0].is_complete(),
        peer_id == local
      );
    }
    raft.shutdown().await.unwrap();
  }

  impl Write for LogCapture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
      self.0.lock().unwrap().extend_from_slice(bytes);
      Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
      Ok(())
    }
  }

  #[tokio::test]
  async fn event_logs_do_not_expose_chat_tokens_values_payloads_or_error_text() {
    let mut fixture = Fixture::new();
    let source = PeerId::random();
    fixture.trust(source).await;
    let capture = LogCapture(Arc::new(Mutex::new(Vec::new())));
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
      .without_time()
      .with_ansi(false)
      .with_max_level(tracing::Level::TRACE)
      .with_writer(move || writer.clone())
      .finish();
    let _subscriber = tracing::subscriber::set_default(subscriber);
    let secret =
      "Authorization: Bearer token-secret private-key-secret kv-value-secret task-payload-secret";
    let now = unix_ms();
    let chat = ChatMessage {
      from: "untrusted display label".into(),
      text: secret.into(),
      ts_unix_ms: now,
    };
    fixture
      .deliver(Some(source), source, GOSSIP_TOPIC, chat.encode_to_vec())
      .await;
    fixture
      .network
      .set_gossip_topic_permissions(
        source,
        GossipTopicPermissions {
          chat: true,
          wasm_inventory: false,
        },
      )
      .unwrap();
    fixture
      .deliver(
        Some(source),
        source,
        "tasks/execute/1",
        chat.encode_to_vec(),
      )
      .await;
    fixture
      .deliver(Some(source), source, GOSSIP_TOPIC, chat.encode_to_vec())
      .await;
    fixture
      .deliver(Some(source), source, GOSSIP_TOPIC, vec![0xff])
      .await;
    super::super::connection::handle_connection_closed(
      &mut std::collections::HashSet::new(),
      source,
      0,
      Some(secret),
    );
    let logs = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("chat_role"));
    assert!(logs.contains("unknown_topic"));
    assert!(logs.contains("chat message"));
    assert!(logs.contains("[REDACTED]"));
    for marker in [
      "Authorization",
      "token-secret",
      "private-key-secret",
      "kv-value-secret",
      "task-payload-secret",
    ] {
      assert!(!logs.contains(marker), "leaked {marker}");
    }
  }
}
