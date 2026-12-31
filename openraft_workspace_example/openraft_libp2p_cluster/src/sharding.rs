use std::{
  collections::{BTreeMap, BTreeSet},
  path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use openraft::BasicNode;
use serde::{Deserialize, Serialize};

use crate::{
  GroupId, NodeId, groups, network::transport::parse_p2p_addr, store, types_kv::key_in_bounds,
};

pub(crate) mod admin;
pub(crate) mod controller;
pub(crate) mod merge;
pub mod operations;
pub mod pagination;
pub(crate) mod placement;
mod pressure;
mod raft_pressure;
pub(crate) mod routing;
mod routing_index;
pub mod scheduling;
pub(crate) use routing::{refresh_topology_from_remote, route_kv_request};

pub const SHARD_TOPOLOGY_FILE: &str = "shard-topology.json";

pub(crate) async fn node_pressure_payload(
  registry: &crate::GroupRegistry,
) -> Result<String, String> {
  let root = registry
    .storage_root()
    .ok_or("node storage root unavailable")?;
  let sample = pressure::node_pressure(registry, root).await;
  sonic_rs::to_string(&sample).map_err(|_| "encode node pressure failed".to_owned())
}
pub const DEFAULT_SHARD_SPLIT_BYTES: u64 = 512 * 1024 * 1024;

pub fn default_shard_split_bytes() -> u64 {
  DEFAULT_SHARD_SPLIT_BYTES
}

pub fn valid_group_id(group_id: &str) -> bool {
  !group_id.is_empty()
    && group_id != "."
    && group_id != ".."
    && group_id
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyGroup {
  pub collection: GroupId,
  pub start: Option<String>,
  pub end: Option<String>,
  pub replicas: BTreeMap<NodeId, BasicNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MigrationKind {
  Split,
  Move,
  Merge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationTask {
  pub id: String,
  pub kind: MigrationKind,
  pub source_group: GroupId,
  pub target_group: GroupId,
  pub collection: GroupId,
  pub start: Option<String>,
  pub end: Option<String>,
  pub target_replicas: BTreeMap<NodeId, BasicNode>,
  #[serde(default)]
  pub source_replicas: BTreeMap<NodeId, BasicNode>,
  #[serde(default)]
  pub generation: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub operation_id: Option<String>,
  #[serde(default)]
  pub created_unix_ms: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub operation_fingerprint: Option<String>,
  #[serde(default)]
  pub phase: operations::MigrationPhase,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardTopology {
  pub version: u64,
  pub next_group_seq: u64,
  pub groups: BTreeMap<GroupId, TopologyGroup>,
  #[serde(default)]
  pub placement_nodes: Vec<(NodeId, BasicNode)>,
  #[serde(default)]
  pub migrations: Vec<MigrationTask>,
  #[serde(default)]
  pub pending_cleanup: Vec<MigrationTask>,
  #[serde(default)]
  pub retired_groups: BTreeSet<GroupId>,
  #[serde(default)]
  pub last_migration_unix_ms: u64,
  #[serde(default)]
  pub migration_policy: scheduling::MigrationPolicy,
  #[serde(default)]
  pub scheduling_policy: scheduling::SchedulingPolicy,
  #[serde(default)]
  pub collection_last_migration_unix_ms: BTreeMap<GroupId, u64>,
  #[serde(default)]
  pub cleanup_history: Vec<operations::CleanupRecord>,
}

#[derive(Clone, Debug)]
pub struct LocalGroupSpec {
  pub group_id: GroupId,
  pub replicas: BTreeMap<NodeId, BasicNode>,
  pub bootstrap_split_target: bool,
}

impl ShardTopology {
  pub fn next_version(&self) -> Result<u64, String> {
    self
      .version
      .checked_add(1)
      .ok_or_else(|| "topology version exhausted".into())
  }

  pub fn from_layout(layout: &ShardLayout) -> Self {
    Self {
      version: 0,
      next_group_seq: 1,
      groups: layout
        .groups
        .iter()
        .map(|(group_id, members)| {
          (
            group_id.clone(),
            TopologyGroup {
              collection: group_id.clone(),
              start: None,
              end: None,
              replicas: members.clone(),
            },
          )
        })
        .collect(),
      migrations: Vec::new(),
      pending_cleanup: Vec::new(),
      retired_groups: BTreeSet::new(),
      last_migration_unix_ms: 0,
      placement_nodes: layout.nodes().into_iter().collect(),
      migration_policy: scheduling::MigrationPolicy::default(),
      scheduling_policy: scheduling::SchedulingPolicy::default(),
      collection_last_migration_unix_ms: BTreeMap::new(),
      cleanup_history: Vec::new(),
    }
  }

  pub fn validate(&self, layout: &ShardLayout) -> anyhow::Result<()> {
    let nodes: BTreeMap<_, _> = self.placement_nodes.iter().cloned().collect();
    ensure!(
      nodes.len() == self.placement_nodes.len(),
      "duplicate jump hash node slots"
    );
    validate_members("placement", &nodes)?;
    ensure!(
      self.groups.contains_key(groups::TASKS),
      "topology must include tasks"
    );
    ensure!(
      self.groups[groups::TASKS].collection == groups::TASKS
        && layout.groups.get(groups::TASKS) == Some(&self.groups[groups::TASKS].replicas),
      "tasks placement must match the configured control group"
    );
    self.validate_scheduling()?;
    let mut collections = BTreeMap::<GroupId, Vec<&TopologyGroup>>::new();
    for retired in &self.retired_groups {
      ensure!(
        valid_group_id(retired) && retired != groups::TASKS && !self.groups.contains_key(retired),
        "invalid or active retired group {retired}"
      );
    }
    for (group_id, group) in &self.groups {
      ensure!(
        valid_group_id(group_id),
        "invalid topology group_id={group_id}"
      );
      ensure!(
        layout.groups.contains_key(&group.collection),
        "unknown topology collection={}",
        group.collection
      );
      if group.collection == groups::TASKS {
        ensure!(
          group_id == groups::TASKS && group.start.is_none() && group.end.is_none(),
          "tasks group cannot be split or ranged"
        );
      }
      if let (Some(start), Some(end)) = (&group.start, &group.end) {
        ensure!(start < end, "empty or inverted range for group {group_id}");
      }
      ensure!(
        !group.replicas.is_empty(),
        "group {group_id} has no replicas"
      );
      validate_members(group_id, &group.replicas)?;
      collections
        .entry(group.collection.clone())
        .or_default()
        .push(group);
    }
    ensure!(
      layout
        .groups
        .keys()
        .all(|collection| collections.contains_key(collection)),
      "topology must cover every configured collection"
    );
    for (collection, mut parts) in collections {
      parts.sort_by(|a, b| a.start.cmp(&b.start));
      ensure!(
        parts.first().is_some_and(|g| g.start.is_none())
          && parts.last().is_some_and(|g| g.end.is_none()),
        "collection {collection} ranges must be unbounded at both ends"
      );
      for window in parts.windows(2) {
        ensure!(
          window[0].end.is_some() && window[0].end == window[1].start,
          "collection {collection} ranges are not contiguous"
        );
      }
    }
    for migration in &self.migrations {
      ensure!(valid_group_id(&migration.id), "invalid migration id");
      let source = self
        .groups
        .get(&migration.source_group)
        .context("migration source missing from topology")?;
      ensure!(
        source.collection != groups::TASKS && source.collection == migration.collection,
        "invalid migration collection"
      );
      ensure!(
        valid_group_id(&migration.target_group),
        "invalid migration target group"
      );
      ensure!(
        !migration.target_replicas.is_empty(),
        "migration target has no replicas"
      );
      validate_members(&migration.target_group, &migration.target_replicas)?;
      match migration.kind {
        MigrationKind::Split => {
          ensure!(
            !self.groups.contains_key(&migration.target_group)
              && !layout.groups.contains_key(&migration.target_group)
              && !self.retired_groups.contains(&migration.target_group),
            "split target already exists"
          );
          let mid = migration.start.as_deref().context("split key missing")?;
          ensure!(
            !mid.starts_with('\0')
              && source.start.as_deref().is_none_or(|start| mid > start)
              && source.end.as_deref().is_none_or(|end| mid < end)
              && migration.end == source.end,
            "split range must be a strict suffix of the source"
          );
        }
        MigrationKind::Move => {
          ensure!(
            migration.target_group == migration.source_group
              && migration.start == source.start
              && migration.end == source.end,
            "move must preserve group and range"
          );
        }
        MigrationKind::Merge => {
          let target = self
            .groups
            .get(&migration.target_group)
            .context("merge target missing")?;
          ensure!(
            migration.source_group != migration.target_group
              && source.collection == target.collection
              && migration.start == source.start
              && migration.end == source.end
              && migration.source_replicas == source.replicas
              && migration.target_replicas == target.replicas
              && adjacent_ranges(source, target),
            "merge requires distinct adjacent groups of the same collection"
          );
        }
      }
    }
    for cleanup in &self.pending_cleanup {
      ensure!(
        valid_group_id(&cleanup.id)
          && matches!(cleanup.kind, MigrationKind::Split | MigrationKind::Merge),
        "invalid range cleanup"
      );
      let target = self
        .groups
        .get(&cleanup.target_group)
        .context("cleanup target missing")?;
      if matches!(cleanup.kind, MigrationKind::Merge) {
        ensure!(
          self.retired_groups.contains(&cleanup.source_group)
            && !cleanup.source_replicas.is_empty()
            && target.collection == cleanup.collection
            && target.replicas == cleanup.target_replicas
            && target
              .start
              .as_ref()
              .is_none_or(|start| cleanup.start.as_ref().is_some_and(|value| value >= start))
            && target
              .end
              .as_ref()
              .is_none_or(|end| cleanup.end.as_ref().is_some_and(|value| value <= end)),
          "merge cleanup range must belong to the surviving target"
        );
        validate_members(&cleanup.source_group, &cleanup.source_replicas)?;
      } else {
        let source = self
          .groups
          .get(&cleanup.source_group)
          .context("cleanup source missing")?;
        ensure!(
          source.collection == cleanup.collection
            && target.collection == cleanup.collection
            && source.end == cleanup.start
            && target.start == cleanup.start
            && target.end == cleanup.end,
          "cleanup range must belong to the committed split target"
        );
      }
    }
    Ok(())
  }

  pub fn collections(&self) -> BTreeSet<GroupId> {
    self.groups.values().map(|g| g.collection.clone()).collect()
  }

  pub fn is_collection(&self, name: &str) -> bool {
    self.groups.values().any(|g| g.collection == name)
  }

  pub fn group_for_key(&self, collection: &str, key: &str) -> Option<GroupId> {
    self
      .groups
      .iter()
      .find(|(_, g)| g.collection == collection && key_in_bounds(key, &g.start, &g.end))
      .map(|(gid, _)| gid.clone())
  }

  pub fn groups_for_collection(&self, collection: &str) -> Vec<GroupId> {
    let mut parts: Vec<(&GroupId, &TopologyGroup)> = self
      .groups
      .iter()
      .filter(|(_, g)| g.collection == collection)
      .collect();
    parts.sort_by(|a, b| a.1.start.cmp(&b.1.start));
    parts.into_iter().map(|(id, _)| id.clone()).collect()
  }

  pub fn physical_members(&self, group_id: &str) -> Option<BTreeMap<NodeId, BasicNode>> {
    if let Some(cleanup) = self
      .pending_cleanup
      .iter()
      .find(|task| matches!(task.kind, MigrationKind::Merge) && task.source_group == group_id)
    {
      return Some(cleanup.source_replicas.clone());
    }
    if let Some(group) = self.groups.get(group_id) {
      let mut members = group.replicas.clone();
      for migration in self
        .migrations
        .iter()
        .filter(|task| task.target_group == group_id)
      {
        members.extend(migration.target_replicas.clone());
      }
      return Some(members);
    }
    self
      .migrations
      .iter()
      .find(|m| m.target_group == group_id)
      .map(|m| m.target_replicas.clone())
  }

  pub fn local_group_specs(&self, node_id: &NodeId) -> BTreeMap<GroupId, LocalGroupSpec> {
    let mut specs = BTreeMap::new();
    for (group_id, group) in &self.groups {
      if group.replicas.contains_key(node_id) {
        specs.insert(
          group_id.clone(),
          LocalGroupSpec {
            group_id: group_id.clone(),
            replicas: group.replicas.clone(),
            bootstrap_split_target: false,
          },
        );
      }
    }
    for migration in &self.migrations {
      if migration.target_replicas.contains_key(node_id) {
        let is_split = matches!(migration.kind, MigrationKind::Split);
        specs
          .entry(migration.target_group.clone())
          .and_modify(|spec: &mut LocalGroupSpec| {
            spec.replicas = migration.target_replicas.clone();
            spec.bootstrap_split_target |= is_split;
          })
          .or_insert_with(|| LocalGroupSpec {
            group_id: migration.target_group.clone(),
            replicas: migration.target_replicas.clone(),
            bootstrap_split_target: is_split,
          });
      }
    }
    for cleanup in &self.pending_cleanup {
      if matches!(cleanup.kind, MigrationKind::Merge)
        && cleanup.source_replicas.contains_key(node_id)
      {
        specs.insert(
          cleanup.source_group.clone(),
          LocalGroupSpec {
            group_id: cleanup.source_group.clone(),
            replicas: cleanup.source_replicas.clone(),
            bootstrap_split_target: false,
          },
        );
      }
    }
    specs
  }

  pub fn cache_path(db_dir: &Path) -> PathBuf {
    db_dir.join(SHARD_TOPOLOGY_FILE)
  }

  pub fn load_cached(db_dir: &Path) -> anyhow::Result<Option<Self>> {
    let path = Self::cache_path(db_dir);
    if !path.exists() {
      return Ok(None);
    }
    let bytes = std::fs::read(&path)
      .with_context(|| format!("read shard topology cache {}", path.display()))?;
    let topology: Self = sonic_rs::from_slice(&bytes).context("decode shard topology cache")?;
    Ok(Some(topology))
  }

  pub fn persist_cached(&self, db_dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(db_dir).context("create shard topology cache dir")?;
    let bytes = sonic_rs::to_vec(self).context("encode shard topology cache")?;
    let temporary_path = db_dir.join(format!(".shard-topology-{}.json", uuid::Uuid::now_v7()));
    let mut file = std::fs::OpenOptions::new()
      .write(true)
      .create_new(true)
      .open(&temporary_path)
      .context("create shard topology cache tmp file")?;
    use std::io::Write;
    file
      .write_all(&bytes)
      .context("write shard topology cache")?;
    file.sync_all().context("sync shard topology cache")?;
    std::fs::rename(&temporary_path, Self::cache_path(db_dir))
      .context("install shard topology cache")?;
    Ok(())
  }
}

fn validate_members(group_id: &str, members: &BTreeMap<NodeId, BasicNode>) -> anyhow::Result<()> {
  for (node_id, node) in members {
    let (peer, _) = parse_p2p_addr(&node.addr)
      .with_context(|| format!("invalid replica address for {group_id}/{node_id}"))?;
    ensure!(
      node_id.as_str() == peer.to_string(),
      "replica {node_id} must match its /p2p peer id"
    );
  }
  Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShardLayout {
  pub groups: BTreeMap<GroupId, BTreeMap<NodeId, BasicNode>>,
}

impl ShardLayout {
  pub fn discovery_id(&self) -> String {
    let mut encoded = Vec::new();
    for (group_id, members) in &self.groups {
      encoded.extend_from_slice(&(group_id.len() as u64).to_le_bytes());
      encoded.extend_from_slice(group_id.as_bytes());
      encoded.extend_from_slice(&(members.len() as u64).to_le_bytes());
      for (node_id, node) in members {
        for value in [node_id.as_str(), node.addr.as_str()] {
          encoded.extend_from_slice(&(value.len() as u64).to_le_bytes());
          encoded.extend_from_slice(value.as_bytes());
        }
      }
    }
    format!("{:016x}", xxhash_rust::xxh3::xxh3_64(&encoded))
  }

  pub fn load(path: &Path) -> anyhow::Result<Self> {
    let bytes =
      std::fs::read(path).with_context(|| format!("read shard layout {}", path.display()))?;
    let layout: Self = sonic_rs::from_slice(&bytes).context("decode shard layout")?;
    layout.validate()?;
    Ok(layout)
  }

  pub fn validate(&self) -> anyhow::Result<()> {
    ensure!(
      self.groups.contains_key(groups::TASKS),
      "shard layout must include tasks"
    );
    let mut addresses = BTreeMap::new();
    for (group_id, members) in &self.groups {
      ensure!(
        !group_id.is_empty()
          && group_id != "."
          && group_id != ".."
          && group_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)),
        "invalid shard group_id={group_id}"
      );
      ensure!(!members.is_empty(), "shard {group_id} has no replicas");
      for (node_id, node) in members {
        let (peer, _) = parse_p2p_addr(&node.addr)
          .with_context(|| format!("invalid replica address for {group_id}/{node_id}"))?;
        ensure!(
          node_id.as_str() == peer.to_string(),
          "replica {node_id} must match its /p2p peer id"
        );
        if let Some(previous) = addresses.insert(node_id, &node.addr) {
          ensure!(
            previous == &node.addr,
            "conflicting addresses for replica {node_id}"
          );
        }
      }
    }
    Ok(())
  }

  pub fn local_groups(&self, node_id: &NodeId) -> Vec<GroupId> {
    self
      .groups
      .iter()
      .filter(|(_, members)| members.contains_key(node_id))
      .map(|(group_id, _)| group_id.clone())
      .collect()
  }

  pub fn nodes(&self) -> BTreeMap<NodeId, BasicNode> {
    self
      .groups
      .values()
      .flat_map(|members| members.iter())
      .map(|(node_id, node)| (node_id.clone(), node.clone()))
      .collect()
  }

  pub fn persist(&self, db_dir: &Path) -> anyhow::Result<()> {
    self.validate()?;
    let path = db_dir.join("shard-layout.json");
    if path.exists() {
      let previous = Self::load(&path)?;
      ensure!(
        previous
          .groups
          .iter()
          .all(|(group, members)| self.groups.get(group) == Some(members)),
        "existing shard placement differs from persisted layout; moving or removing a collection \
         requires data migration"
      );
      if previous == *self {
        return Ok(());
      }
    } else {
      for entry in std::fs::read_dir(db_dir).context("inspect shard database directory")? {
        let entry = entry?;
        ensure!(
          !(entry.file_type()?.is_dir()
            && (entry.path().join("CURRENT").exists() || entry.path().join("snapshots").is_dir())),
          "existing unsharded data in {}; use a fresh --db and migrate data first",
          entry.path().display()
        );
      }
    }
    let bytes = sonic_rs::to_vec(self).context("encode persisted shard layout")?;
    let temporary_path = db_dir.join(format!(".shard-layout-{}.json", uuid::Uuid::now_v7()));
    let mut file = std::fs::OpenOptions::new()
      .write(true)
      .create_new(true)
      .open(&temporary_path)
      .context("create persisted shard layout")?;
    use std::io::Write;
    file
      .write_all(&bytes)
      .context("write persisted shard layout")?;
    file.sync_all().context("sync persisted shard layout")?;
    std::fs::rename(temporary_path, path).context("install persisted shard layout")?;
    Ok(())
  }

  pub fn check_membership(&self, db_dir: &Path, node_id: &NodeId) -> anyhow::Result<()> {
    self.check_membership_with_topology(db_dir, node_id, None)
  }

  pub fn check_membership_with_topology(
    &self,
    db_dir: &Path,
    node_id: &NodeId,
    topology: Option<&ShardTopology>,
  ) -> anyhow::Result<()> {
    for group_id in self.local_groups(node_id) {
      let moved = topology.is_some_and(|topology| {
        topology.retired_groups.contains(&group_id)
          || topology.groups.get(&group_id).is_some_and(|g| {
            g.replicas.keys().collect::<BTreeSet<_>>() != self.groups[&group_id].keys().collect()
          })
      });
      if moved {
        continue;
      }
      if let Some(membership) = store::read_persisted_membership_for_group(db_dir, &group_id)? {
        let expected = &self.groups[&group_id];
        let voters: BTreeSet<_> = membership.membership().voter_ids().collect();
        ensure!(
          voters == expected.keys().cloned().collect(),
          "persisted membership for shard {group_id} differs from layout; data migration is \
           required"
        );
      }
    }
    Ok(())
  }
}

pub(crate) fn adjacent_ranges(source: &TopologyGroup, target: &TopologyGroup) -> bool {
  (source.end.is_some() && source.end == target.start)
    || (target.end.is_some() && target.end == source.start)
}

#[cfg(test)]
mod tests;
