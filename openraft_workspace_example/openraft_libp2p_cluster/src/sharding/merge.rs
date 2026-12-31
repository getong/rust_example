use super::{MigrationKind, MigrationTask, ShardTopology, adjacent_ranges};
use crate::groups;

pub(super) fn build_merge_task(
  topology: &ShardTopology,
  source_group: &str,
  target_group: &str,
) -> Result<MigrationTask, String> {
  let source = topology
    .groups
    .get(source_group)
    .ok_or_else(|| format!("unknown source_group={source_group}"))?;
  let target = topology
    .groups
    .get(target_group)
    .ok_or_else(|| format!("unknown target_group={target_group}"))?;
  if source_group == target_group
    || source.collection == groups::TASKS
    || source.collection != target.collection
    || !adjacent_ranges(source, target)
  {
    return Err("merge requires distinct adjacent groups of the same business collection".into());
  }
  Ok(MigrationTask {
    id: format!("mig-{}", topology.next_group_seq.max(1)),
    kind: MigrationKind::Merge,
    source_group: source_group.into(),
    target_group: target_group.into(),
    collection: source.collection.clone(),
    start: source.start.clone(),
    end: source.end.clone(),
    source_replicas: source.replicas.clone(),
    target_replicas: target.replicas.clone(),
    generation: topology.next_version()?,
    phase: Default::default(),
    last_error: None,
    operation_id: None,
    operation_fingerprint: None,
    created_unix_ms: super::admin::now_unix_ms(),
  })
}

pub(super) fn commit_merge(
  topology: &mut ShardTopology,
  migration: &MigrationTask,
) -> Result<(), String> {
  let source = topology
    .groups
    .get(&migration.source_group)
    .ok_or("merge source missing")?
    .clone();
  let target = topology
    .groups
    .get_mut(&migration.target_group)
    .ok_or("merge target missing")?;
  if !adjacent_ranges(&source, target) || source.collection != target.collection {
    return Err("merge ranges are no longer adjacent".into());
  }
  if source.end.is_some() && source.end == target.start {
    target.start = source.start;
  } else {
    target.end = source.end;
  }
  topology.groups.remove(&migration.source_group);
  topology
    .retired_groups
    .insert(migration.source_group.clone());
  Ok(())
}
