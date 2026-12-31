use clap::Parser;
use libp2p::{PeerId, identity};
use openraft::BasicNode;
use sonic_rs::JsonValueMutTrait;

use super::*;

fn update() -> MetadataUpdate {
  let peer = PeerId::from(identity::Keypair::generate_ed25519().public());
  let members = BTreeMap::from([(
    crate::NodeId::from(peer),
    BasicNode {
      addr: format!("/ip4/127.0.0.1/tcp/4001/p2p/{peer}"),
    },
  )]);
  let layout = ShardLayout {
    groups: BTreeMap::from([("tasks".into(), members.clone()), ("users".into(), members)]),
  };
  let opt = Opt::try_parse_from([
    "node",
    "--id",
    &peer.to_string(),
    "--listen",
    "/ip4/127.0.0.1/tcp/4001",
    "--db",
    "unused",
  ])
  .unwrap();
  MetadataUpdate {
    expected_version: 0,
    topology: ShardTopology::from_layout(&layout),
    layout,
    settings: ShardSettings::from_opt(&opt),
    config: BTreeMap::from([(
      "schema".into(),
      sonic_rs::json!({"users": {"primary_key": "id"}}),
    )]),
  }
}

#[test]
fn shard_byte_threshold_defaults_and_survives_metadata_roundtrip() {
  let request = update();
  assert_eq!(request.settings.split_keys, 0);
  assert_eq!(request.settings.split_bytes, 536_870_912);
  let mut legacy = sonic_rs::to_value(&request.settings).unwrap();
  legacy.as_object_mut().unwrap().remove(&"split_bytes");
  let settings: ShardSettings = sonic_rs::from_value(&legacy).unwrap();
  assert_eq!(settings.split_bytes, 536_870_912);
  let mut opt = Opt::try_parse_from([
    "node",
    "--id",
    "unused",
    "--listen",
    "/ip4/127.0.0.1/tcp/4001",
    "--db",
    "unused",
    "--shard-split-bytes",
    "1024",
  ])
  .unwrap();
  assert_eq!(opt.shard_split_bytes, 1024);
  settings.apply(&mut opt);
  assert_eq!(opt.shard_split_bytes, 536_870_912);
}

#[test]
fn collection_limits_accept_unlimited_and_preserve_explicit_values() {
  let mut request = update();
  assert_eq!(request.settings.max_groups_per_collection, 0);
  let mut record = None;
  for limit in [0, 64, 1024, 0] {
    request.settings.max_groups_per_collection = limit;
    request.expected_version = record
      .as_ref()
      .map_or(0, |record: &MetadataRecord| record.version);
    request.validate("shop").unwrap();
    let previous = record
      .as_ref()
      .map(|record| sonic_rs::to_string(record).unwrap());
    let saved = next_record("shop", previous.as_deref(), request.clone()).unwrap();
    let encoded = sonic_rs::to_string(&saved).unwrap();
    let decoded: MetadataRecord = sonic_rs::from_str(&encoded).unwrap();
    assert_eq!(decoded.settings.max_groups_per_collection, limit);
    let mut opt = Opt::try_parse_from([
      "node",
      "--id",
      "unused",
      "--listen",
      "/ip4/127.0.0.1/tcp/4001",
      "--db",
      "unused",
      "--shard-max-groups-per-collection",
      "2048",
    ])
    .unwrap();
    assert_eq!(opt.shard_max_groups_per_collection, 2048);
    decoded.settings.apply(&mut opt);
    assert_eq!(opt.shard_max_groups_per_collection, limit);
    record = Some(saved);
  }
}

#[test]
fn metadata_cas_rejects_stale_writers_and_topology_regressions() {
  let initial = update();
  let mut record = next_record("shop", None, initial.clone()).unwrap();
  assert_eq!(record.version, 1);
  let previous = sonic_rs::to_string(&record).unwrap();
  assert!(next_record("shop", Some(&previous), initial).is_err());
  let mut next = record.as_update();
  next.topology.version = 1;
  record = next_record("shop", Some(&previous), next).unwrap();
  let previous = sonic_rs::to_string(&record).unwrap();
  let mut next = record.as_update();
  next.topology.version = 0;
  assert!(next_record("shop", Some(&previous), next).is_err());
  let mut next = record.as_update();
  next.topology.next_group_seq += 1;
  assert!(next_record("shop", Some(&previous), next).is_err());
  let mut next = record.as_update();
  next.layout.groups.remove("users");
  assert!(next_record("shop", Some(&previous), next).is_err());
  let mut next = record.as_update();
  next
    .config
    .insert("retention_days".into(), sonic_rs::json!(30));
  let changed = next_record("shop", Some(&previous), next).unwrap();
  assert_eq!(changed.version, 3);
  assert_eq!(changed.config["retention_days"], 30);
}

#[test]
fn metadata_validates_ids_layouts_and_endpoint_origins() {
  let mut request = update();
  assert!(request.validate("../escape").is_err());
  request.topology.groups.remove("users");
  assert!(request.validate("shop").is_err());
  assert!(MetadataClient::new(&["http://127.0.0.1:3100".into()]).is_ok());
  assert!(MetadataClient::new(&["https://127.0.0.1:3100".into()]).is_ok());
  for endpoint in [
    "file:///etc",
    "http://localhost/metadata",
    "http://localhost?x=1",
  ] {
    assert!(MetadataClient::new(&[endpoint.into()]).is_err());
  }
}

#[test]
fn metadata_bootstrap_keeps_newer_local_topology_and_checks_node_roles() {
  let directory = tempfile::tempdir().unwrap();
  check_node_role(directory.path(), false).unwrap();
  assert!(check_node_role(directory.path(), true).is_err());
  let record = next_record("shop", None, update()).unwrap();
  let mut local = record.topology.clone();
  local.version = 8;
  local.persist_cached(directory.path()).unwrap();
  persist_bootstrap(directory.path(), &record).unwrap();
  assert_eq!(
    ShardTopology::load_cached(directory.path())
      .unwrap()
      .unwrap(),
    local
  );
  let cached: MetadataRecord =
    sonic_rs::from_slice(&std::fs::read(directory.path().join(BOOTSTRAP_FILE)).unwrap()).unwrap();
  assert_eq!(cached, record);
  assert!(cached.validate("another-cluster").is_err());
  let mut conflicting = record.clone();
  conflicting
    .config
    .insert("conflict".into(), sonic_rs::json!(true));
  assert!(persist_bootstrap(directory.path(), &conflicting).is_err());
  conflicting.cluster_id = "another-cluster".into();
  conflicting.version += 1;
  assert!(persist_bootstrap(directory.path(), &conflicting).is_err());
}

#[tokio::test]
async fn metadata_commands_apply_cas_atomically_and_survive_store_reopen() {
  use openraft::{
    EntryPayload, RaftTypeConfig,
    alias::LogIdOf,
    entry::RaftEntry,
    storage::{RaftSnapshotBuilder, RaftStateMachine},
    vote::RaftLeaderIdExt,
  };

  use crate::TypeConfig;

  let directory = tempfile::tempdir().unwrap();
  let (log, mut machine, data) = crate::store::open_store_for_group(directory.path(), GROUP_ID)
    .await
    .unwrap();
  let winner = update();
  let mut stale = winner.clone();
  stale.config.insert("stale".into(), sonic_rs::json!(true));
  let entries: Vec<_> = [winner, stale]
    .into_iter()
    .enumerate()
    .map(|(index, update)| {
      <TypeConfig as RaftTypeConfig>::Entry::new(
        LogIdOf::<TypeConfig>::new(
          <TypeConfig as RaftTypeConfig>::LeaderId::new_committed(1, crate::NodeId::new("node-a")),
          index as u64 + 1,
        ),
        EntryPayload::Normal(crate::types_kv::Request::MetadataUpdate {
          cluster_id: "shop".into(),
          update,
        }),
      )
    })
    .collect();
  machine
    .apply(futures::stream::iter(
      entries.into_iter().map(|entry| Ok((entry, None))),
    ))
    .await
    .unwrap();
  let encoded = data.get(&record_key("shop")).await.unwrap().unwrap();
  let record: MetadataRecord = sonic_rs::from_str(&encoded).unwrap();
  assert_eq!(record.version, 1);
  assert!(!record.config.contains_key("stale"));
  machine.build_snapshot().await.unwrap();
  drop((log, machine, data));
  let (_log, _machine, reopened) = crate::store::open_store_for_group(directory.path(), GROUP_ID)
    .await
    .unwrap();
  assert_eq!(
    reopened.get(&record_key("shop")).await.unwrap().unwrap(),
    encoded
  );
}
