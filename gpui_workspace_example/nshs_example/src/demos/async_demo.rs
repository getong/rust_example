use nshs::VmConfig;

use crate::{clock::FakeClock, host, section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let source = ts_file("async_pipeline.ts");
  let mut out = String::new();

  let mut vm = host::registry::new_vm(VmConfig::default());
  let clock = FakeClock::new(1_795_000_000_000);
  let handle = clock.handle();
  vm.set_clock(clock);
  vm.load("async_pipeline.ts", &source)?;
  vm.get_func::<(), ()>("startPipeline")?.call(&mut vm, ())?;
  vm.block_on_idle()?;
  out.push_str(&format!(
    "pipeline: {}\n",
    vm.get_func::<(), String>("report")?.call(&mut vm, ())?
  ));
  out.push_str(&format!("clock now: {} ms\n", handle.now_ms()));

  let before = vm.get_func::<(), i32>("timerCount")?.call(&mut vm, ())?;
  vm.get_func::<(), ()>("startTimers")?.call(&mut vm, ())?;
  vm.block_on_idle()?;
  let after = vm.get_func::<(), i32>("timerCount")?.call(&mut vm, ())?;
  out.push_str(&format!("timers: {before} -> {after}\n"));

  out.push_str(&format!(
    "unhandled rejection: {:?}\n",
    vm.unhandled_rejection()
  ));

  Ok(section("5. Async host functions, Promises & timers", &out))
}
