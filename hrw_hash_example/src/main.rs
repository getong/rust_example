use std::hash::{BuildHasher, BuildHasherDefault};

use hrw_hash::{DefaultHasher, HrwNodes};

fn main() {
  let query_key = std::env::args()
    .nth(1)
    .unwrap_or_else(|| "user:1001".to_owned());
  let keys: Vec<String> = (0 .. 10_000).map(|index| format!("user:{index}")).collect();
  let mut node_ids = vec!["node-a", "node-b", "node-c"];

  let initial = HrwNodes::new(node_ids.iter().copied());
  let initial_assignments = assignments(&initial, &keys);
  show_lookup("初始节点", &node_ids, &initial, &query_key);
  show_distribution(&node_ids, &initial_assignments);

  node_ids.push("node-d");
  let expanded = HrwNodes::new(node_ids.iter().copied());
  let expanded_assignments = assignments(&expanded, &keys);
  show_lookup("新增 node-d", &node_ids, &expanded, &query_key);
  show_distribution(&node_ids, &expanded_assignments);
  show_migrations(&keys, &initial_assignments, &expanded_assignments);
  assert!(
    initial_assignments
      .iter()
      .zip(&expanded_assignments)
      .all(|(previous, current)| previous == current || *current == Some("node-d")),
    "新增节点时，发生迁移的 key 只能迁往新增节点"
  );

  node_ids.retain(|node| *node != "node-b");
  let reduced = HrwNodes::new(node_ids.iter().copied());
  let reduced_assignments = assignments(&reduced, &keys);
  show_lookup("移除 node-b", &node_ids, &reduced, &query_key);
  show_distribution(&node_ids, &reduced_assignments);
  show_migrations(&keys, &expanded_assignments, &reduced_assignments);
  assert!(
    expanded_assignments
      .iter()
      .zip(&reduced_assignments)
      .all(|(previous, current)| previous == current || *previous == Some("node-b")),
    "移除节点时，只有原本属于该节点的 key 会迁移"
  );

  let empty = HrwNodes::<&str>::new([]);
  show_lookup("所有节点下线", &[], &empty, &query_key);
  println!("\n已验证 10,000 条 key 的增删节点迁移规则。");
}

fn assignments<'node>(nodes: &HrwNodes<&'node str>, keys: &[String]) -> Vec<Option<&'node str>> {
  keys
    .iter()
    .map(|key| nodes.sorted(key).next().copied())
    .collect()
}

fn show_lookup(title: &str, node_ids: &[&str], nodes: &HrwNodes<&str>, key: &str) {
  let key_hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(key);
  let ranked_nodes: Vec<&str> = nodes.sorted(&key).copied().collect();

  println!("\n=== {title} ===");
  println!("在线节点：{node_ids:?}");
  println!("查询 key：{key}，key hash：0x{key_hash:016x}");
  println!("HRW 优先级（从高到低）：{ranked_nodes:?}");
  println!(
    "归属节点：{}",
    ranked_nodes.first().copied().unwrap_or("无可用节点")
  );
  let replicas: Vec<&str> = ranked_nodes.into_iter().take(2).collect();
  println!("前两个候选节点（可作为主、副本）：{replicas:?}");
}

fn show_distribution(node_ids: &[&str], assignments: &[Option<&str>]) {
  println!("{} 条 key 的分布：", assignments.len());
  for node in node_ids {
    let count = assignments
      .iter()
      .filter(|owner| **owner == Some(*node))
      .count();
    println!("  {node}: {count}");
  }
}

fn show_migrations(keys: &[String], previous: &[Option<&str>], current: &[Option<&str>]) {
  let changed = previous
    .iter()
    .zip(current)
    .filter(|(before, after)| before != after)
    .count();
  let percentage = changed as f64 / keys.len() as f64 * 100.0;
  println!("迁移：{changed}/{} 条 key（{percentage:.2}%）", keys.len());
  println!("前 8 条迁移示例：");
  for ((key, before), after) in keys
    .iter()
    .zip(previous)
    .zip(current)
    .filter(|((_, before), after)| before != after)
    .take(8)
  {
    println!(
      "  {key}: {} -> {}",
      before.unwrap_or("无可用节点"),
      after.unwrap_or("无可用节点")
    );
  }
}
