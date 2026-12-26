use fastbloom::{AtomicBloomFilter, BloomFilter};
use foldhash::fast::RandomState;

fn main() {
  println!("fastbloom：用较少内存快速判断元素是否可能存在。\n");
  example_fixed_size();
  example_false_positive_rate();
  example_custom_hasher();
  example_concurrent_inserts();
}

fn example_fixed_size() {
  println!("1. 固定空间：使用 1024 位，预计插入 2 个元素。");
  let mut filter = BloomFilter::with_num_bits(1024).expected_items(2);
  filter.insert("42");
  filter.insert("🦀");

  assert!(filter.contains("42"));
  assert!(filter.contains("🦀"));
  println!("已插入的 42 和 🦀 都能查到。\n");
}

fn example_false_positive_rate() {
  println!("2. 目标误判率：0.001 即 0.1%，根据初始元素数量配置过滤器。");
  let filter = BloomFilter::with_false_pos(0.001).items(["42", "🦀"].iter());

  assert!(filter.contains("42"));
  assert!(filter.contains("🦀"));

  let candidate = "未插入的元素";
  if filter.contains(candidate) {
    println!("查询“{candidate}”：可能存在；本例中未插入，因此这是误判。");
  } else {
    println!("查询“{candidate}”：确定不存在，可跳过后续数据库查询。");
  }
  println!("contains 返回 true 时，仍需查询真实数据以确认存在。\n");
}

fn example_custom_hasher() {
  println!("3. 自定义哈希：使用 foldhash 的 RandomState 构建过滤器。");
  let filter = BloomFilter::with_num_bits(1024)
    .hasher(RandomState::default())
    .items(["42", "🦀"].iter());

  assert!(filter.contains("42"));
  assert!(filter.contains("🦀"));
  println!("替换哈希实现后，仍通过 insert / contains 插入和查询。\n");
}

fn example_concurrent_inserts() {
  println!("4. 并发写入：多个线程共享 AtomicBloomFilter。");
  let filter = AtomicBloomFilter::with_num_bits(1024).expected_items(2);

  std::thread::scope(|scope| {
    scope.spawn(|| filter.insert("42"));
    scope.spawn(|| filter.insert("🦀"));
  });

  assert!(filter.contains("42"));
  assert!(filter.contains("🦀"));
  println!("等待两个线程完成后，确认它们插入的元素都能查到。");
}
