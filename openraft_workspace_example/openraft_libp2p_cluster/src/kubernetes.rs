use anyhow::ensure;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct GroupCapacity {
  pub group_id: String,
  pub bytes: u64,
  pub replicas: u64,
  pub splittable: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CapacitySnapshot {
  pub topology_version: u64,
  pub migrating: bool,
  pub groups: Vec<GroupCapacity>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ScalePlan {
  pub current_capacity_nodes: u64,
  pub target_capacity_nodes: u64,
  pub required_nodes: u64,
  pub at_limit: bool,
}

pub struct CapacityPolicy {
  pub shard_bytes: u64,
  pub groups_per_node: u64,
  pub bytes_per_node: u64,
  pub max_capacity_nodes: u64,
  pub scale_step: u64,
}

impl CapacityPolicy {
  pub fn plan(
    &self,
    snapshot: &CapacitySnapshot,
    base_nodes: u64,
    capacity_nodes: u64,
  ) -> anyhow::Result<ScalePlan> {
    ensure!(self.shard_bytes >= 4, "shard bytes must be at least 4");
    ensure!(
      self.groups_per_node > 0 && self.bytes_per_node > 0 && self.scale_step > 0,
      "capacity limits and scale step must be positive"
    );
    ensure!(
      !snapshot.groups.is_empty(),
      "capacity snapshot has no groups"
    );
    let target_bytes = self.shard_bytes / 4 * 3;
    let mut slots = 0u64;
    let mut replicated_bytes = 0u64;
    let mut minimum_nodes = 0u64;
    for group in &snapshot.groups {
      ensure!(group.replicas > 0, "group has no replicas");
      minimum_nodes = minimum_nodes.max(group.replicas);
      let projected = if group.splittable {
        group.bytes.div_ceil(target_bytes).max(1)
      } else {
        1
      };
      slots = slots.saturating_add(projected.saturating_mul(group.replicas));
      replicated_bytes =
        replicated_bytes.saturating_add(group.bytes.saturating_mul(group.replicas));
    }
    let required_nodes = slots
      .div_ceil(self.groups_per_node)
      .max(replicated_bytes.div_ceil(self.bytes_per_node))
      .max(minimum_nodes);
    let desired = required_nodes.saturating_sub(base_nodes);
    let target = desired
      .min(self.max_capacity_nodes)
      .min(capacity_nodes.saturating_add(self.scale_step))
      .max(capacity_nodes);
    Ok(ScalePlan {
      current_capacity_nodes: capacity_nodes,
      target_capacity_nodes: if snapshot.migrating {
        capacity_nodes
      } else {
        target
      },
      required_nodes,
      at_limit: desired > self.max_capacity_nodes,
    })
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn policy() -> CapacityPolicy {
    CapacityPolicy {
      shard_bytes: 512,
      groups_per_node: 2,
      bytes_per_node: 1024,
      max_capacity_nodes: 12,
      scale_step: 3,
    }
  }

  fn snapshot(bytes: u64) -> CapacitySnapshot {
    CapacitySnapshot {
      topology_version: 1,
      migrating: false,
      groups: vec![GroupCapacity {
        group_id: "users".into(),
        bytes,
        replicas: 3,
        splittable: true,
      }],
    }
  }

  #[test]
  fn forecasts_splits_with_headroom_and_bounds_each_scale() {
    let plan = policy().plan(&snapshot(4096), 3, 0).unwrap();
    assert_eq!(plan.required_nodes, 17);
    assert_eq!(plan.target_capacity_nodes, 3);
    assert!(plan.at_limit);
    assert_eq!(
      policy()
        .plan(&snapshot(4096), 3, 12)
        .unwrap()
        .target_capacity_nodes,
      12
    );
  }

  #[test]
  fn never_shrinks_and_waits_for_migration() {
    assert_eq!(
      policy()
        .plan(&snapshot(0), 3, 6)
        .unwrap()
        .target_capacity_nodes,
      6
    );
    let mut pending = snapshot(4096);
    pending.migrating = true;
    assert_eq!(
      policy().plan(&pending, 3, 0).unwrap().target_capacity_nodes,
      0
    );
  }

  #[test]
  fn accounts_for_unsplittable_values_and_rejects_invalid_metrics() {
    let mut single = snapshot(4096);
    single.groups[0].splittable = false;
    assert_eq!(policy().plan(&single, 3, 0).unwrap().required_nodes, 12);
    single.groups[0].replicas = 0;
    assert!(policy().plan(&single, 3, 0).is_err());
    let mut invalid = policy();
    invalid.groups_per_node = 0;
    assert!(invalid.plan(&snapshot(0), 3, 0).is_err());
  }
}
