use nshs::{GcConfig, Vm, VmConfig};

use crate::{section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let source = ts_file("gc_churn.ts");
  let mut out = String::new();

  let small = GcConfig {
    gc_percent: 25,
    min_heap: 16 << 10,
    start_heap: 0,
    burst_heap: 0,
    ..GcConfig::default()
  };

  for (label, config) in [
    (
      "incremental small heap",
      VmConfig {
        gc: GcConfig {
          incremental: true,
          ..small
        },
        ..VmConfig::default()
      },
    ),
    (
      "stop-the-world small heap",
      VmConfig {
        gc: GcConfig {
          incremental: false,
          ..small
        },
        ..VmConfig::default()
      },
    ),
    (
      "gc_stress (verify roots)",
      VmConfig {
        gc: GcConfig {
          verify: true,
          ..small
        },
        gc_stress: true,
        jit_loop_rounds: 1,
        ..VmConfig::default()
      },
    ),
  ] {
    let mut vm = Vm::with_config(config);
    vm.load("gc_churn.ts", &source)?;
    let churn = vm.get_func::<(i32,), String>("churn")?;
    let result = churn.call(&mut vm, (30_000,))?;
    let stats = vm.gc_stats();
    out.push_str(&format!(
      "{label}: {result}\n  collections={} (incremental={}), pauses={}, max={:.0} us, p99<={} us, \
       arena={} B\n",
      stats.collections,
      stats.incremental_collections,
      stats.pauses,
      stats.pause_max_ns as f64 / 1000.0,
      stats.pause_quantile_us(0.99),
      stats.arena_bytes,
    ));
  }

  let mut vm = Vm::with_config(VmConfig::default());
  vm.load("gc_churn.ts", &source)?;
  let churn = vm.get_func::<(i32,), String>("churn")?;
  let _ = churn.call(&mut vm, (5_000,))?;
  vm.collect_gc();
  vm.collect_soon();
  vm.trim_memory();
  let mut dump = vm.heap_dump();
  dump.sort_by_key(|a| std::cmp::Reverse(a.bytes));
  out.push_str("heap dump (top 6 types):\n");
  for t in dump.iter().take(6) {
    out.push_str(&format!(
      "  {:>7} objects  {:>9} B  {}\n",
      t.count, t.bytes, t.name
    ));
  }

  Ok(section("7. Garbage collection", &out))
}
