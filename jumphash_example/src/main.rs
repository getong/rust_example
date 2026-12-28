use std::collections::{BTreeMap, BTreeSet};

use jumphash::JumpHasher;

type NodeId = &'static str;
type Store = BTreeMap<NodeId, BTreeMap<String, String>>;

const SAMPLE_KEYS: usize = 100_000;
const SHARD_COUNT: u32 = 12;

#[derive(Clone)]
struct ShardMap {
  epoch: u64,
  owners: [NodeId; SHARD_COUNT as usize],
}

impl ShardMap {
  fn shard(&self, hasher: &JumpHasher, key: &str) -> usize {
    hasher.slot(&key, SHARD_COUNT) as usize
  }

  fn owner(&self, hasher: &JumpHasher, key: &str) -> NodeId {
    self.owners[self.shard(hasher, key)]
  }

  fn snapshot(&self, hasher: &JumpHasher, keys: &[String]) -> Vec<NodeId> {
    keys.iter().map(|key| self.owner(hasher, key)).collect()
  }
}

fn direct_snapshot(hasher: &JumpHasher, nodes: &[NodeId], keys: &[String]) -> Vec<NodeId> {
  assert!(!nodes.is_empty(), "禁止对空节点列表计算路由");
  assert_eq!(
    nodes.iter().copied().collect::<BTreeSet<_>>().len(),
    nodes.len(),
    "直连模式的节点 ID 必须唯一"
  );
  let count = u32::try_from(nodes.len()).expect("演示节点数必须能用 u32 表示");
  keys
    .iter()
    .map(|key| nodes[hasher.slot(&key.as_str(), count) as usize])
    .collect()
}

fn report(title: &str, keys: &[String], before: &[NodeId], after: &[NodeId]) -> usize {
  assert_eq!(keys.len(), before.len());
  assert_eq!(keys.len(), after.len());
  let old_nodes: BTreeSet<_> = before.iter().copied().collect();
  let new_nodes: BTreeSet<_> = after.iter().copied().collect();
  let retained: BTreeSet<_> = old_nodes.intersection(&new_nodes).copied().collect();
  let mut transitions = BTreeMap::new();
  let mut moved = 0;
  let mut between_retained = 0;

  for (&old, &new) in before.iter().zip(after) {
    if old != new {
      moved += 1;
      between_retained += usize::from(retained.contains(old) && retained.contains(new));
      *transitions.entry((old, new)).or_insert(0_usize) += 1;
    }
  }

  println!("\n{title}");
  println!(
    "  迁移 {moved}/{} 个 key（{:.2}%），保留节点之间迁移 {between_retained} 个",
    keys.len(),
    moved as f64 * 100.0 / keys.len() as f64
  );
  for ((old, new), count) in transitions {
    println!("  {old} -> {new}: {count}");
  }
  for ((key, old), new) in keys
    .iter()
    .zip(before)
    .zip(after)
    .filter(|((_, old), new)| old != new)
    .take(2)
  {
    println!("  示例 {key}: {old} -> {new}");
  }
  moved
}

fn assert_only_target(before: &[NodeId], after: &[NodeId], target: NodeId) {
  assert_eq!(before.len(), after.len());
  assert!(
    before
      .iter()
      .zip(after)
      .all(|(old, new)| old == new || *new == target),
    "扩容只能把 key 迁到新增节点"
  );
}

fn assert_only_source(before: &[NodeId], after: &[NodeId], source: NodeId) {
  assert_eq!(before.len(), after.len());
  assert!(
    before
      .iter()
      .zip(after)
      .all(|(old, new)| old == new || *old == source),
    "缩容只能迁移被删除节点上的 key"
  );
}

fn demo_direct(hasher: &JumpHasher, keys: &[String]) {
  let original = vec!["node-A", "node-C", "node-E"];
  let before = direct_snapshot(hasher, &original, keys);

  println!("一、直接把桶编号当作节点列表下标");
  println!("初始桶表：{original:?}");

  let mut appended = original.clone();
  appended.push("node-B");
  let after_append = direct_snapshot(hasher, &appended, keys);
  println!("末尾追加：{appended:?}");
  let appended_count = report(
    "[正确] 3 -> 4，末尾追加 node-B",
    keys,
    &before,
    &after_append,
  );
  assert!(appended_count > 0);
  assert_only_target(&before, &after_append, "node-B");
  println!("  理论迁移比例约 1/4；node-B 名字排在中间也必须使用新桶编号 3。");

  let mut inserted = original.clone();
  inserted.insert(1, "node-B");
  let after_insert = direct_snapshot(hasher, &inserted, keys);
  let inserted_count = report(
    "[陷阱] 在下标 1 插入 node-B，旧桶编号对应的节点改变",
    keys,
    &before,
    &after_insert,
  );
  assert!(inserted_count > appended_count);
  println!("  插入后的桶表：{inserted:?}");

  let mut sorted_discovery = appended.clone();
  sorted_discovery.sort_unstable();
  assert_eq!(sorted_discovery, inserted);
  println!("  服务发现重新按名字排序，也会得到同一个错误桶表。");

  let mut reordered = original.clone();
  reordered.reverse();
  let after_reorder = direct_snapshot(hasher, &reordered, keys);
  assert!(
    report(
      "[陷阱] 节点数不变，只改变列表顺序",
      keys,
      &before,
      &after_reorder
    ) > 0
  );

  let mut tail_removed = appended.clone();
  assert_eq!(tail_removed.pop(), Some("node-B"));
  let after_tail_removal = direct_snapshot(hasher, &tail_removed, keys);
  report(
    "[正确] 4 -> 3，删除最后一个桶",
    keys,
    &after_append,
    &after_tail_removal,
  );
  assert_only_source(&after_append, &after_tail_removal, "node-B");
  assert_eq!(before, after_tail_removal);

  let mut middle_removed = appended.clone();
  assert_eq!(middle_removed.remove(1), "node-C");
  let after_middle_removal = direct_snapshot(hasher, &middle_removed, keys);
  report(
    "[陷阱] 删除中间的 node-C，后续节点整体前移",
    keys,
    &after_append,
    &after_middle_removal,
  );
  assert!(
    after_append
      .iter()
      .zip(&after_middle_removal)
      .any(|(old, new)| *old != "node-C" && old != new)
  );
  println!("  remove 后：{middle_removed:?}");

  let mut swapped_removed = appended.clone();
  assert_eq!(swapped_removed.swap_remove(1), "node-C");
  let after_swap_removal = direct_snapshot(hasher, &swapped_removed, keys);
  report(
    "[陷阱] swap_remove 用末尾节点填洞，仍会改变旧桶归属",
    keys,
    &after_append,
    &after_swap_removal,
  );
  assert!(
    after_append
      .iter()
      .zip(&after_swap_removal)
      .any(|(old, new)| *old != "node-C" && old != new)
  );
  println!("  swap_remove 后：{swapped_removed:?}");

  let other_seed = JumpHasher::new_with_keys(1, 2);
  let different_client = direct_snapshot(&other_seed, &original, keys);
  assert!(
    report(
      "[陷阱] 相同节点列表，不同哈希种子",
      keys,
      &before,
      &different_client
    ) > 0
  );
  let restarted = JumpHasher::new_with_keys(0, 0);
  assert_eq!(before, direct_snapshot(&restarted, &original, keys));
  println!("  new() / default() 随机初始化；所有客户端应共享并持久化相同种子。");
  println!("  固定种子后，模拟重启的路由完全一致。");
}

fn put(
  store: &mut Store,
  active: &ShardMap,
  hasher: &JumpHasher,
  request_epoch: u64,
  key: &str,
  value: &str,
) -> Result<(), &'static str> {
  if request_epoch != active.epoch {
    return Err("路由版本过期：刷新配置后重试");
  }
  store
    .entry(active.owner(hasher, key))
    .or_default()
    .insert(key.to_owned(), value.to_owned());
  Ok(())
}

fn get<'store>(
  store: &'store Store,
  active: &ShardMap,
  hasher: &JumpHasher,
  key: &str,
) -> Option<&'store str> {
  store
    .get(active.owner(hasher, key))?
    .get(key)
    .map(String::as_str)
}

fn demo_cutover(hasher: &JumpHasher, keys: &[String], old: &ShardMap, next: &ShardMap) {
  assert!(next.epoch > old.epoch);
  let mut store = Store::new();
  for key in keys {
    put(&mut store, old, hasher, old.epoch, key, "before-cutover").expect("初始路由版本应当有效");
  }

  println!(
    "\n三、存储迁移：单进程、暂停写入的切换模拟（{} 条记录）",
    keys.len()
  );
  let missing = keys
    .iter()
    .filter(|key| get(&store, next, hasher, key).is_none())
    .count();
  assert!(missing > 0);
  println!("[陷阱] 只修改路由表、不迁移数据，新路由会读不到 {missing} 条记录。");
  println!("[安全顺序] 暂停并排空写入 -> 复制分片 -> 校验 -> 发布新 epoch -> 恢复写入");

  let mut copied = 0;
  for key in keys {
    if old.owner(hasher, key) != next.owner(hasher, key) {
      let value = get(&store, old, hasher, key)
        .expect("源记录必须存在")
        .to_owned();
      store
        .entry(next.owner(hasher, key))
        .or_default()
        .insert(key.clone(), value);
      copied += 1;
    }
  }
  assert_eq!(copied, missing);
  assert!(
    keys
      .iter()
      .all(|key| get(&store, next, hasher, key) == Some("before-cutover"))
  );

  let active = next;
  let key = &keys[0];
  let stale_write = put(&mut store, active, hasher, old.epoch, key, "stale-write");
  assert_eq!(stale_write, Err("路由版本过期：刷新配置后重试"));
  assert_eq!(get(&store, active, hasher, key), Some("before-cutover"));
  println!(
    "  已复制并校验 {copied} 条记录，当前 epoch={}，旧版本写入被拒绝。",
    active.epoch
  );
  put(
    &mut store,
    active,
    hasher,
    active.epoch,
    key,
    "after-cutover",
  )
  .expect("新版本写入应当成功");
  assert_eq!(get(&store, active, hasher, key), Some("after-cutover"));
  println!("  刷新版本后的写入和读取成功；旧副本暂时保留，清理应延后。");
  println!("  这里没有并发写入；线上无停写迁移还需要快照、增量追平和写入栅栏。");
}

fn demo_shards(hasher: &JumpHasher, keys: &[String]) {
  let initial = ShardMap {
    epoch: 1,
    owners: std::array::from_fn(|shard| ["node-A", "node-C", "node-E"][shard % 3]),
  };
  let before = initial.snapshot(hasher, keys);

  println!("\n二、规避方式：key -> 固定的 12 个逻辑分片 -> 物理节点");
  println!("所有阶段都调用 slot(key, 12)，物理节点数变化不改变逻辑分片数。");
  let mut expanded = initial.clone();
  expanded.epoch = 2;
  for shard in [0, 1, 2] {
    expanded.owners[shard] = "node-B";
  }
  for (shard, (&old, &new)) in initial.owners.iter().zip(&expanded.owners).enumerate() {
    if old != new {
      println!("  shard {shard}: {old} -> {new}");
    }
  }
  let after_expansion = expanded.snapshot(hasher, keys);
  assert!(
    report(
      "[安全扩容] 新增 node-B，只把明确选中的分片迁给它",
      keys,
      &before,
      &after_expansion,
    ) > 0
  );
  assert_only_target(&before, &after_expansion, "node-B");

  let mut contracted = expanded.clone();
  contracted.epoch = 3;
  for (shard, owner) in [(4, "node-A"), (7, "node-E"), (10, "node-B")] {
    assert_eq!(contracted.owners[shard], "node-C");
    contracted.owners[shard] = owner;
  }
  assert!(!contracted.owners.contains(&"node-C"));
  let after_contraction = contracted.snapshot(hasher, keys);
  report(
    "[安全缩容] 任意下线 node-C，只迁移它拥有的分片",
    keys,
    &after_expansion,
    &after_contraction,
  );
  assert_only_source(&after_expansion, &after_contraction, "node-C");

  for (epoch, map) in [(1, &initial), (2, &expanded), (3, &contracted)] {
    let mut counts = BTreeMap::new();
    for owner in map.owners {
      *counts.entry(owner).or_insert(0_usize) += 1;
    }
    println!("  epoch={epoch}，每个物理节点的分片数：{counts:?}");
  }
  println!("  节点展示顺序不参与路由；node ID 必须稳定，shard -> owner 映射需持久化。");
  demo_cutover(hasher, &keys[.. 2_000], &initial, &expanded);
}

fn main() {
  let hasher = JumpHasher::new_with_keys(0, 0);
  let keys: Vec<_> = (0 .. SAMPLE_KEYS)
    .map(|number| format!("user:{number:06}"))
    .collect();

  println!("Jump Hash 动态节点演示：固定种子 (0, 0)，{SAMPLE_KEYS} 个固定 key\n");
  println!("限制针对连续桶编号 0..N，并不是禁止某个名字的物理节点加入集群。\n");
  demo_direct(&hasher, &keys);
  demo_shards(&hasher, &keys);
  println!("\n全部演示断言通过。路由计算只决定归属，不会自动搬运已有数据。");
}
