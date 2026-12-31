use libp2p::{PeerId, identity};
use sonic_rs::JsonValueMutTrait;

use super::*;

fn replica(port: u16) -> (NodeId, BasicNode) {
  let peer = PeerId::from(identity::Keypair::generate_ed25519().public());
  (
    NodeId::new(peer.to_string()),
    BasicNode {
      addr: format!("/ip4/127.0.0.1/tcp/{port}/p2p/{peer}"),
    },
  )
}

fn layout() -> ShardLayout {
  let first = replica(4101);
  let second = replica(4102);
  ShardLayout {
    groups: BTreeMap::from([
      (groups::TASKS.into(), BTreeMap::from([first.clone()])),
      (groups::USERS.into(), BTreeMap::from([first])),
      (groups::ORDERS.into(), BTreeMap::from([second])),
    ]),
  }
}

#[test]
fn topology_next_version_refuses_exhaustion() {
  let mut topology = ShardTopology::from_layout(&layout());
  topology.version = u64::MAX - 1;
  assert_eq!(topology.next_version().unwrap(), u64::MAX);
  topology.version = u64::MAX;
  assert_eq!(
    topology.next_version().unwrap_err(),
    "topology version exhausted"
  );
}

#[test]
fn placements_assign_only_selected_collections() {
  let layout = layout();
  layout.validate().unwrap();
  let first = layout.groups[groups::USERS].keys().next().unwrap();
  let second = layout.groups[groups::ORDERS].keys().next().unwrap();
  assert_eq!(
    layout.local_groups(first),
    vec![groups::TASKS, groups::USERS]
  );
  assert_eq!(layout.local_groups(second), vec![groups::ORDERS]);
  assert_eq!(layout.nodes().len(), 2);
  let registry = crate::GroupRegistry::with_layout(layout);
  assert!(registry.contains_group(groups::ORDERS));
  assert!(registry.get(groups::ORDERS).is_none());
  assert!(!registry.contains_group("unknown"));
}

#[test]
fn rejects_invalid_placements() {
  let mut layout = layout();
  layout.groups.remove(groups::TASKS);
  assert!(layout.validate().is_err());
  let mut layout = self::layout();
  layout
    .groups
    .insert("../escape".into(), layout.groups[groups::USERS].clone());
  assert!(layout.validate().is_err());
  layout.groups.remove("../escape");
  layout.groups.insert(
    "users.secondary".into(),
    layout.groups[groups::USERS].clone(),
  );
  assert!(layout.validate().is_err());
  layout.groups.remove("users.secondary");
  layout.groups.get_mut(groups::ORDERS).unwrap().clear();
  assert!(layout.validate().is_err());
}

#[test]
fn rejects_peer_mismatch_and_conflicting_addresses() {
  let mut layout = layout();
  let replica = layout.groups[groups::USERS].clone();
  layout.groups.insert("another".into(), replica);
  layout
    .groups
    .get_mut("another")
    .unwrap()
    .values_mut()
    .next()
    .unwrap()
    .addr = layout.groups[groups::ORDERS]
    .values()
    .next()
    .unwrap()
    .addr
    .clone();
  assert!(layout.validate().is_err());
  let mut layout = self::layout();
  let mut replica = layout.groups[groups::USERS].clone();
  let node = replica.values_mut().next().unwrap();
  node.addr = node.addr.replace("4101", "4201");
  layout.groups.insert("another".into(), replica);
  assert!(layout.validate().is_err());
}

#[test]
fn persisted_layout_prevents_accidental_reassignment() {
  let db = tempfile::tempdir().unwrap();
  let layout = layout();
  layout.persist(db.path()).unwrap();
  layout.persist(db.path()).unwrap();
  assert_eq!(
    ShardLayout::load(&db.path().join("shard-layout.json")).unwrap(),
    layout
  );
  let mut changed = layout.clone();
  changed
    .groups
    .insert(groups::USERS.into(), changed.groups[groups::ORDERS].clone());
  assert!(changed.persist(db.path()).is_err());
}

#[test]
fn new_collections_can_be_added_without_reassigning_existing_data() {
  let db = tempfile::tempdir().unwrap();
  let mut layout = layout();
  layout.persist(db.path()).unwrap();
  layout
    .groups
    .insert("new_collection".into(), BTreeMap::from([replica(4301)]));
  layout.persist(db.path()).unwrap();
  assert_eq!(
    ShardLayout::load(&db.path().join("shard-layout.json")).unwrap(),
    layout
  );
  layout.groups.remove(groups::USERS);
  assert!(layout.persist(db.path()).is_err());
}

#[test]
fn legacy_data_requires_explicit_migration() {
  let db = tempfile::tempdir().unwrap();
  std::fs::create_dir(db.path().join("old_collection")).unwrap();
  std::fs::write(db.path().join("old_collection/CURRENT"), "MANIFEST-000001").unwrap();
  assert!(layout().persist(db.path()).is_err());
  assert!(!db.path().join("shard-layout.json").exists());
  let snapshot_db = tempfile::tempdir().unwrap();
  std::fs::create_dir_all(snapshot_db.path().join("old_collection/snapshots")).unwrap();
  assert!(layout().persist(snapshot_db.path()).is_err());
}

#[test]
fn shard_topology_tiles_and_builds_split_and_move_specs() {
  let layout = layout();
  let (n3, b3) = replica(4103);
  let (n4, b4) = replica(4104);

  let mut topo = ShardTopology::from_layout(&layout);
  topo.validate(&layout).unwrap();
  assert_eq!(
    topo.group_for_key("users", "any"),
    Some("users".to_string())
  );
  assert_eq!(
    topo.groups_for_collection("users"),
    vec!["users".to_string()]
  );

  topo.groups.get_mut("users").unwrap().end = Some("m".to_string());
  topo.groups.insert(
    "users-s1".to_string(),
    TopologyGroup {
      collection: "users".to_string(),
      start: Some("m".to_string()),
      end: None,
      replicas: BTreeMap::from([(n3.clone(), b3.clone()), (n4.clone(), b4.clone())]),
    },
  );
  topo.version = 1;
  topo.validate(&layout).unwrap();

  assert_eq!(topo.group_for_key("users", ""), Some("users".to_string()));
  assert_eq!(topo.group_for_key("users", "a"), Some("users".to_string()));
  assert_eq!(
    topo.group_for_key("users", "lzz"),
    Some("users".to_string())
  );
  assert_eq!(
    topo.group_for_key("users", "m"),
    Some("users-s1".to_string())
  );
  assert_eq!(
    topo.group_for_key("users", "z"),
    Some("users-s1".to_string())
  );
  assert_eq!(
    topo.groups_for_collection("users"),
    vec!["users".to_string(), "users-s1".to_string()]
  );

  let mut bad_gap = topo.clone();
  bad_gap.groups.get_mut("users-s1").unwrap().start = Some("n".to_string());
  assert!(bad_gap.validate(&layout).is_err());

  let mut bad_tasks = topo.clone();
  bad_tasks.groups.get_mut(groups::TASKS).unwrap().end = Some("m".to_string());
  assert!(bad_tasks.validate(&layout).is_err());

  let (u_node, _) = layout.groups[groups::USERS]
    .keys()
    .next()
    .map(|k| (k.clone(), ()))
    .unwrap();
  let mut split_topo = topo.clone();
  split_topo.groups.remove("users-s1");
  split_topo.groups.get_mut("users").unwrap().end = None;
  split_topo.migrations.push(MigrationTask {
    id: "mig-split".to_string(),
    phase: Default::default(),
    last_error: None,
    kind: MigrationKind::Split,
    source_group: "users".to_string(),
    target_group: "users-s1".to_string(),
    collection: "users".to_string(),
    start: Some("m".to_string()),
    end: None,
    target_replicas: BTreeMap::from([(n3.clone(), b3.clone()), (n4.clone(), b4.clone())]),
    source_replicas: BTreeMap::new(),
    generation: 0,
    operation_id: None,
    operation_fingerprint: None,
    created_unix_ms: 0,
  });
  split_topo.validate(&layout).unwrap();
  let specs_n3 = split_topo.local_group_specs(&n3);
  assert!(specs_n3["users-s1"].bootstrap_split_target);
  assert!(
    !split_topo
      .local_group_specs(&u_node)
      .contains_key("users-s1")
  );
  assert!(split_topo.physical_members("users-s1").is_some());
  assert!(split_topo.physical_members("missing").is_none());

  let mut move_topo = ShardTopology::from_layout(&layout);
  move_topo.migrations.push(MigrationTask {
    id: "mig-move".to_string(),
    phase: Default::default(),
    last_error: None,
    kind: MigrationKind::Move,
    source_group: "users".to_string(),
    target_group: "users".to_string(),
    collection: "users".to_string(),
    start: None,
    end: None,
    target_replicas: BTreeMap::from([(n3.clone(), b3.clone()), (n4.clone(), b4.clone())]),
    source_replicas: BTreeMap::new(),
    generation: 0,
    operation_id: None,
    operation_fingerprint: None,
    created_unix_ms: 0,
  });
  move_topo.validate(&layout).unwrap();
  let move_specs_n3 = move_topo.local_group_specs(&n3);
  assert!(move_specs_n3.contains_key("users"));
  assert!(!move_specs_n3["users"].bootstrap_split_target);
  assert_eq!(move_specs_n3["users"].replicas.len(), 2);
  assert!(!move_topo.local_group_specs(&u_node).is_empty());
}

#[test]
fn unbounded_ranges_overlap_and_adjacent_ranges_do_not() {
  use crate::types_kv::bounds_overlap;

  let bounds = [
    None,
    Some("a".to_string()),
    Some("m".to_string()),
    Some("z".to_string()),
  ];
  for start in &bounds {
    for end in &bounds {
      if matches!((start, end), (Some(start), Some(end)) if start >= end) {
        continue;
      }
      assert!(bounds_overlap(start, end, &None, &None));
      assert!(bounds_overlap(&None, &None, start, end));
    }
  }
  assert!(!bounds_overlap(
    &None,
    &Some("m".into()),
    &Some("m".into()),
    &None
  ));
  assert!(!bounds_overlap(
    &Some("m".into()),
    &None,
    &None,
    &Some("m".into())
  ));
}

#[test]
fn rejects_invalid_migration_sources_ranges_and_targets() {
  let layout = layout();
  let topology = ShardTopology::from_layout(&layout);
  let candidates = layout.nodes();
  let task =
    admin::build_split_migration_with_mid(&topology, "users", "m".into(), None, &candidates)
      .unwrap();
  for change in ["source", "collection", "start", "end", "target", "id"] {
    let mut bad = topology.clone();
    let mut task = task.clone();
    match change {
      "source" => task.source_group = "missing".into(),
      "collection" => task.collection = "orders".into(),
      "start" => task.start = None,
      "end" => task.end = Some("z".into()),
      "target" => task.target_group = "orders".into(),
      "id" => task.id = "bad/id".into(),
      _ => unreachable!(),
    }
    bad.migrations.push(task);
    assert!(bad.validate(&layout).is_err(), "accepted invalid {change}");
  }
  let mut ranged = topology;
  ranged.groups.get_mut("users").unwrap().start = Some("m".into());
  assert!(
    admin::build_split_migration_with_mid(&ranged, "users", "m".into(), None, &candidates).is_err()
  );
  assert!(
    admin::build_split_migration_with_mid(&ranged, "tasks", "m".into(), None, &candidates).is_err()
  );
}

#[test]
fn moving_groups_route_to_both_current_and_target_replicas() {
  let layout = layout();
  let registry = crate::GroupRegistry::with_layout(layout.clone());
  let mut topology = ShardTopology::from_layout(&layout);
  let targets: Vec<_> = layout.groups["orders"].keys().cloned().collect();
  let migration = admin::build_move_task(&registry, &topology, "users", &targets).unwrap();
  topology.migrations.push(migration);
  let members = topology.physical_members("users").unwrap();
  assert_eq!(members.len(), 2);
  assert!(layout.nodes().keys().all(|node| members.contains_key(node)));
}

#[test]
fn balancing_spreads_collections_and_converges_without_oscillation() {
  let layout = layout();
  let mut topology = ShardTopology::from_layout(&layout);
  for collection in ["users", "orders"] {
    let replicas = topology.groups[collection].replicas.clone();
    topology.groups.get_mut(collection).unwrap().end = Some("m".into());
    topology.groups.insert(
      format!("{collection}-s1"),
      TopologyGroup {
        collection: collection.into(),
        start: Some("m".into()),
        end: Some("t".into()),
        replicas: replicas.clone(),
      },
    );
    topology.groups.insert(
      format!("{collection}-s2"),
      TopologyGroup {
        collection: collection.into(),
        start: Some("t".into()),
        end: None,
        replicas,
      },
    );
  }
  let nodes = layout.nodes();
  let mut steps = 0;
  while let Some((group_id, targets)) = controller::balance_candidates(&topology, &nodes)
    .into_iter()
    .next()
  {
    topology.groups.get_mut(&group_id).unwrap().replicas = targets
      .into_iter()
      .map(|node| (node.clone(), nodes[&node].clone()))
      .collect();
    steps += 1;
    assert!(steps < 20, "balancer did not converge");
  }
  assert!(steps >= 2, "balanced totals hid per-collection skew");
  for collection in ["users", "orders"] {
    let counts: Vec<usize> = nodes
      .keys()
      .map(|node| {
        topology
          .groups
          .values()
          .filter(|group| group.collection == collection && group.replicas.contains_key(node))
          .count()
      })
      .collect();
    assert_eq!(counts.iter().sum::<usize>(), 3);
    assert!(counts.iter().max().unwrap() - counts.iter().min().unwrap() <= 1);
  }
  topology.validate(&layout).unwrap();
}

#[test]
fn jump_hash_preserves_primary_slots_when_a_node_is_appended() {
  let layout = layout();
  let mut topology = ShardTopology::from_layout(&layout);
  let nodes = layout.nodes();
  let newcomer = replica(4103);
  let mut expanded = nodes.clone();
  expanded.insert(newcomer.0.clone(), newcomer.1.clone());
  let original = topology.placement_nodes.clone();
  assert!(placement::append_nodes(&mut topology, &expanded));
  assert_eq!(
    &topology.placement_nodes[.. original.len()],
    original.as_slice()
  );
  assert!(!placement::append_nodes(&mut topology, &expanded));
  let mut moved = 0;
  for index in 0 .. 2048 {
    let group = format!("users-s{index}");
    let before = placement::replica_order(&ShardTopology::from_layout(&layout), &group, &nodes);
    let after = placement::replica_order(&topology, &group, &expanded);
    assert_eq!(after.len(), expanded.len());
    assert_eq!(after.iter().collect::<BTreeSet<_>>().len(), expanded.len());
    if before[0] != after[0] {
      assert_eq!(after[0], newcomer.0);
      moved += 1;
    }
  }
  assert!(
    moved > 400 && moved < 1000,
    "unexpected remapping count: {moved}"
  );
  topology.validate(&layout).unwrap();
}

#[test]
fn jump_hash_keeps_offline_slots_and_selects_distinct_live_replicas() {
  let layout = layout();
  let topology = ShardTopology::from_layout(&layout);
  let mut nodes = layout.nodes();
  let offline = nodes.pop_first().unwrap().0;
  let order = placement::replica_order(&topology, "users", &nodes);
  assert_eq!(order.len(), nodes.len());
  assert!(!order.contains(&offline));
  assert!(placement::replica_order(&topology, "users", &BTreeMap::new()).is_empty());
  assert_eq!(topology.placement_nodes.len(), 2);
}

#[test]
fn topology_supports_old_snapshots_and_rejects_duplicate_slots() {
  let layout = layout();
  let mut topology = ShardTopology::from_layout(&layout);
  let mut encoded = sonic_rs::to_value(&topology).unwrap();
  encoded.as_object_mut().unwrap().remove(&"placement_nodes");
  let restored: ShardTopology = sonic_rs::from_value(&encoded).unwrap();
  restored.validate(&layout).unwrap();
  assert!(restored.placement_nodes.is_empty());
  topology
    .placement_nodes
    .push(topology.placement_nodes[0].clone());
  assert!(topology.validate(&layout).is_err());
}

#[test]
fn replica_repair_preserves_quorum_and_replica_count() {
  let mut layout = layout();
  let mut nodes = layout.nodes();
  let third = replica(4103);
  let spare = replica(4104);
  nodes.insert(third.0.clone(), third.1.clone());
  layout.groups.insert("users".into(), nodes.clone());
  let mut topology = ShardTopology::from_layout(&layout);
  nodes.insert(spare.0.clone(), spare.1.clone());
  placement::append_nodes(&mut topology, &nodes);
  let failed = topology.groups["users"]
    .replicas
    .keys()
    .next()
    .unwrap()
    .clone();
  let available = nodes
    .iter()
    .filter(|(node, _)| *node != &failed)
    .map(|(node, address)| (node.clone(), address.clone()))
    .collect();
  let repairs =
    controller::repair_candidates(&topology, &available, &BTreeSet::from([failed.clone()]));
  let targets = &repairs
    .iter()
    .find(|(group, _)| group == "users")
    .unwrap()
    .1;
  assert_eq!(targets.len(), 3);
  assert_eq!(targets.iter().collect::<BTreeSet<_>>().len(), 3);
  assert!(!targets.contains(&failed));
  assert!(targets.contains(&spare.0));
  assert!(repairs.iter().all(|(group, _)| group != groups::TASKS));
  let unavailable: BTreeSet<_> = topology.groups["users"]
    .replicas
    .keys()
    .take(2)
    .cloned()
    .collect();
  let available = nodes
    .into_iter()
    .filter(|(node, _)| !unavailable.contains(node))
    .collect();
  assert!(
    controller::repair_candidates(&topology, &available, &unavailable)
      .iter()
      .all(|(group, _)| group != "users")
  );
}

#[test]
fn discovered_nodes_become_valid_migration_targets() {
  let layout = layout();
  let registry = crate::GroupRegistry::with_layout(layout.clone());
  let mut topology = ShardTopology::from_layout(&layout);
  let newcomer = replica(4103);
  placement::append_nodes(&mut topology, &BTreeMap::from([newcomer.clone()]));
  let task = admin::build_move_task(&registry, &topology, "users", &[newcomer.0.clone()]).unwrap();
  assert_eq!(task.target_replicas, BTreeMap::from([newcomer]));
  assert_eq!(layout.discovery_id(), layout.clone().discovery_id());
  let mut other = layout.clone();
  other.groups.remove("orders");
  assert_ne!(layout.discovery_id(), other.discovery_id());
}

#[test]
fn merge_retires_only_adjacent_groups_and_keeps_cleanup_replicas() {
  let layout = layout();
  let mut topology = ShardTopology::from_layout(&layout);
  let source_replicas = topology.groups["users"].replicas.clone();
  let target_replicas = topology.groups["orders"].replicas.clone();
  topology.groups.get_mut("users").unwrap().end = Some("m".into());
  topology.groups.insert(
    "users-right".into(),
    TopologyGroup {
      collection: "users".into(),
      start: Some("m".into()),
      end: None,
      replicas: target_replicas.clone(),
    },
  );
  topology.validate(&layout).unwrap();
  for (source, target) in [
    ("users", "users"),
    ("users", "orders"),
    ("tasks", "users"),
    ("missing", "users"),
  ] {
    assert!(merge::build_merge_task(&topology, source, target).is_err());
  }
  let task = merge::build_merge_task(&topology, "users", "users-right").unwrap();
  topology.migrations.push(task.clone());
  topology.validate(&layout).unwrap();
  merge::commit_merge(&mut topology, &task).unwrap();
  topology.migrations.clear();
  topology.pending_cleanup.push(task.clone());
  topology.validate(&layout).unwrap();
  assert_eq!(topology.groups["users-right"].start, None);
  assert_eq!(
    topology.group_for_key("users", ""),
    Some("users-right".into())
  );
  assert_eq!(
    topology.physical_members("users"),
    Some(source_replicas.clone())
  );
  let source_node = source_replicas.keys().next().unwrap();
  assert!(
    topology
      .local_group_specs(source_node)
      .contains_key("users")
  );
  let mut invalid = topology.clone();
  invalid.pending_cleanup[0].source_replicas.clear();
  assert!(invalid.validate(&layout).is_err());
  topology.pending_cleanup.clear();
  topology.validate(&layout).unwrap();
  assert!(topology.retired_groups.contains("users"));
  assert!(topology.physical_members("users").is_none());
  assert!(
    !topology
      .local_group_specs(source_node)
      .contains_key("users")
  );
  assert!(merge::build_merge_task(&topology, "users-right", "users-right").is_err());
  let serialized = sonic_rs::to_string(&topology).unwrap();
  let recovered: ShardTopology = sonic_rs::from_str(&serialized).unwrap();
  assert_eq!(recovered, topology);
  recovered.validate(&layout).unwrap();
}

#[test]
fn merge_rejects_nonadjacent_ranges_and_keeps_other_fences_owned_elsewhere() {
  let layout = layout();
  let mut topology = ShardTopology::from_layout(&layout);
  let replicas = topology.groups["users"].replicas.clone();
  topology.groups.get_mut("users").unwrap().end = Some("m".into());
  for (id, start, end) in [
    ("users-middle", Some("m"), Some("t")),
    ("users-right", Some("t"), None),
  ] {
    topology.groups.insert(
      id.into(),
      TopologyGroup {
        collection: "users".into(),
        start: start.map(String::from),
        end: end.map(String::from),
        replicas: replicas.clone(),
      },
    );
  }
  assert!(merge::build_merge_task(&topology, "users", "users-right").is_err());
  let task = merge::build_merge_task(&topology, "users-middle", "users").unwrap();
  topology.migrations.push(task.clone());
  topology.validate(&layout).unwrap();
  merge::commit_merge(&mut topology, &task).unwrap();
  topology.migrations.clear();
  topology.pending_cleanup.push(task);
  topology.validate(&layout).unwrap();
  assert_eq!(topology.groups["users"].end.as_deref(), Some("t"));
  assert_eq!(topology.groups_for_collection("users").len(), 2);
}
