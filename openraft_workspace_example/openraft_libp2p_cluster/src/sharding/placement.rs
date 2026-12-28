use std::collections::{BTreeMap, BTreeSet};

use openraft::BasicNode;

use super::ShardTopology;
use crate::NodeId;

pub(super) fn replica_order(
  topology: &ShardTopology,
  group_id: &str,
  candidates: &BTreeMap<NodeId, BasicNode>,
) -> Vec<NodeId> {
  let mut slots: Vec<_> = topology
    .placement_nodes
    .iter()
    .map(|(node, _)| node.clone())
    .collect();
  let existing: BTreeSet<_> = slots.iter().cloned().collect();
  slots.extend(
    candidates
      .keys()
      .filter(|node| !existing.contains(*node))
      .cloned(),
  );
  let Ok(slot_count) = u32::try_from(slots.len()) else {
    return Vec::new();
  };
  if slot_count == 0 {
    return Vec::new();
  }
  let hasher = jumphash::JumpHasher::new_with_keys(0, 0);
  let mut selected = BTreeSet::new();
  let mut ordered = Vec::with_capacity(candidates.len());
  for replica in 0 .. candidates.len() {
    let key = format!("{group_id}\0{replica}");
    let start = hasher.slot(&key, slot_count) as usize;
    for offset in 0 .. slots.len() {
      let node = &slots[(start + offset) % slots.len()];
      if candidates.contains_key(node) && selected.insert(node.clone()) {
        ordered.push(node.clone());
        break;
      }
    }
  }
  ordered
}

pub(super) fn append_nodes(
  topology: &mut ShardTopology,
  nodes: &BTreeMap<NodeId, BasicNode>,
) -> bool {
  let mut changed = false;
  for (node_id, node) in nodes {
    if let Some((_, stored)) = topology
      .placement_nodes
      .iter_mut()
      .find(|(id, _)| id == node_id)
    {
      if stored != node {
        *stored = node.clone();
        changed = true;
      }
    } else {
      topology
        .placement_nodes
        .push((node_id.clone(), node.clone()));
      changed = true;
    }
  }
  changed
}
