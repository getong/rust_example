use std::{
  cell::RefCell,
  collections::BTreeMap,
  sync::{Arc, Weak},
  time::Instant,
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

  fn estimated_heap_bytes(&self) -> usize {
    self
      .collections
      .iter()
      .map(|(collection, ranges)| {
        collection.capacity()
          + ranges.capacity() * size_of::<RangeEntry>()
          + ranges
            .iter()
            .map(|range| {
              range.group_id.capacity()
                + range.start.as_ref().map_or(0, String::capacity)
                + range.end.as_ref().map_or(0, String::capacity)
            })
            .sum::<usize>()
      })
      .sum()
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
    let started = Instant::now();
    let index = RangeIndex::build(topology);
    metrics::histogram!("shard_route_index_build_seconds").record(started.elapsed().as_secs_f64());
    metrics::histogram!("shard_route_index_estimated_heap_bytes")
      .record(index.estimated_heap_bytes() as f64);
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

#[cfg(test)]
mod tests {
  use std::{hint::black_box, sync::Barrier, thread};

  use super::*;

  #[test]
  #[ignore = "routing benchmark; run explicitly with --ignored --nocapture"]
  fn routing_index_worker_scaling_benchmark() {
    for range_count in [64usize, 1024, 16_384] {
      let mut topology: ShardTopology =
        sonic_rs::from_str(r#"{"version":1,"next_group_seq":1,"groups":{}}"#).unwrap();
      for position in 0 .. range_count {
        topology.groups.insert(
          format!("users-{position}"),
          super::super::TopologyGroup {
            collection: "users".into(),
            replicas: BTreeMap::new(),
            start: (position > 0).then(|| format!("{position:08}")),
            end: (position + 1 < range_count).then(|| format!("{:08}", position + 1)),
          },
        );
      }
      let topology = Arc::new(topology);
      for worker_count in [1usize, 4, 16] {
        let ready = Arc::new(Barrier::new(worker_count + 1));
        let workers: Vec<_> = (0 .. worker_count)
          .map(|_| {
            let topology = topology.clone();
            let ready = ready.clone();
            thread::spawn(move || {
              let started = Instant::now();
              let heap = with_index(&topology, RangeIndex::estimated_heap_bytes);
              let build = started.elapsed();
              ready.wait();
              ready.wait();
              let mut timings = Vec::with_capacity(10_000);
              let key = format!("{:08}", range_count / 2);
              for _ in 0 .. 10_000 {
                let started = Instant::now();
                black_box(group_for_key(
                  black_box(&topology),
                  "users",
                  black_box(&key),
                ));
                timings.push(started.elapsed().as_nanos());
              }
              (heap, build.as_nanos(), timings)
            })
          })
          .collect();
        ready.wait();
        let rss_kib = std::process::Command::new("ps")
          .args(["-o", "rss=", "-p", &std::process::id().to_string()])
          .output()
          .ok()
          .filter(|output| output.status.success())
          .and_then(|output| String::from_utf8(output.stdout).ok())
          .and_then(|output| output.trim().parse::<u64>().ok());
        ready.wait();
        let mut timings = Vec::new();
        let mut total_heap = 0usize;
        let mut total_build = 0u128;
        for worker in workers {
          let (heap, build, samples) = worker.join().unwrap();
          total_heap += heap;
          total_build += build;
          timings.extend(samples);
        }
        timings.sort_unstable();
        eprintln!(
          "ranges={range_count} workers={worker_count} estimated_heap_bytes={total_heap} \
           mean_build_ns={} route_p50_ns={} route_p99_ns={} rss_kib={rss_kib:?}",
          total_build / worker_count as u128,
          timings[timings.len() / 2],
          timings[timings.len() * 99 / 100]
        );
      }
    }
  }
}
