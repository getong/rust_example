use std::{
  cell::RefCell,
  collections::BTreeMap,
  sync::{Arc, Weak},
};

use super::ShardTopology;
use crate::GroupId;

struct RangeEntry {
  start: Option<String>,
  end: Option<String>,
  group_id: GroupId,
}

struct RangeIndex {
  collections: BTreeMap<GroupId, Vec<RangeEntry>>,
}

impl RangeIndex {
  fn build(topology: &ShardTopology) -> Self {
    let mut collections: BTreeMap<GroupId, Vec<RangeEntry>> = BTreeMap::new();
    for (group_id, group) in &topology.groups {
      collections
        .entry(group.collection.clone())
        .or_default()
        .push(RangeEntry {
          start: group.start.clone(),
          end: group.end.clone(),
          group_id: group_id.clone(),
        });
    }
    for ranges in collections.values_mut() {
      ranges.sort_by(|left, right| left.start.cmp(&right.start));
    }
    Self { collections }
  }

  fn group_for_key(&self, collection: &str, key: &str) -> Option<GroupId> {
    let ranges = self.collections.get(collection)?;
    let index =
      ranges.partition_point(|range| range.start.as_deref().is_none_or(|start| start <= key));
    let range = ranges.get(index.checked_sub(1)?)?;
    range
      .end
      .as_deref()
      .is_none_or(|end| key < end)
      .then(|| range.group_id.clone())
  }
}

struct CachedIndex {
  topology: Weak<ShardTopology>,
  index: RangeIndex,
}

thread_local! {
  static INDEXES: RefCell<Vec<CachedIndex>> = const { RefCell::new(Vec::new()) };
}

fn with_index<ResultValue>(
  topology: &Arc<ShardTopology>,
  inspect: impl FnOnce(&RangeIndex) -> ResultValue,
) -> ResultValue {
  INDEXES.with_borrow_mut(|cached| {
    cached.retain(|entry| entry.topology.strong_count() > 0);
    if let Some(entry) = cached
      .iter()
      .find(|entry| entry.topology.ptr_eq(&Arc::downgrade(topology)))
    {
      metrics::counter!("shard_route_index_access_total", "result" => "hit").increment(1);
      return inspect(&entry.index);
    }
    metrics::counter!("shard_route_index_access_total", "result" => "miss").increment(1);
    if cached.len() >= 8 {
      cached.remove(0);
    }
    let index = RangeIndex::build(topology);
    let result = inspect(&index);
    cached.push(CachedIndex {
      topology: Arc::downgrade(topology),
      index,
    });
    result
  })
}

pub(super) fn group_for_key(
  topology: &Arc<ShardTopology>,
  collection: &str,
  key: &str,
) -> Option<GroupId> {
  with_index(topology, |index| index.group_for_key(collection, key))
}

pub(super) fn groups_for_collection(
  topology: &Arc<ShardTopology>,
  collection: &str,
) -> Vec<GroupId> {
  with_index(topology, |index| {
    index
      .collections
      .get(collection)
      .map(|ranges| ranges.iter().map(|range| range.group_id.clone()).collect())
      .unwrap_or_default()
  })
}

pub(super) fn is_collection(topology: &Arc<ShardTopology>, collection: &str) -> bool {
  with_index(topology, |index| index.collections.contains_key(collection))
}
