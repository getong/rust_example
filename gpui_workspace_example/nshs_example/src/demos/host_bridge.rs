use nshs::VmConfig;

use crate::{host, section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let source = ts_file("host_bridge.ts");
  let mut out = String::new();

  let mut vm = host::registry::new_vm(VmConfig::default());
  vm.load("host_bridge.ts", &source)?;
  vm.get_func::<(), ()>("startAsyncModule")?
    .call(&mut vm, ())?;
  vm.block_on_idle()?;

  for name in [
    "mathModule",
    "shapesModule",
    "callbacks",
    "ledgerClass",
    "rawGlobals",
  ] {
    let f = vm.get_func::<(), String>(name)?;
    out.push_str(&format!("{name}(): {}\n", f.call(&mut vm, ())?));
  }

  out.push_str(&format!(
    "asyncMath: {}\n",
    vm.get_func::<(), String>("getAsyncMath")?
      .call(&mut vm, ())?
  ));

  let handlers = std::mem::take(
    &mut vm
      .data::<host::iter::Handlers>()
      .expect("Handlers")
      .callbacks,
  );
  out.push_str(&format!("rooted callbacks: {}\n", handlers.len()));
  for round in 0 .. 3 {
    let name = format!("ev{round}");
    let results: Vec<i32> = handlers
      .iter()
      .map(|h| h.call(&mut vm, (name.clone(),)))
      .collect::<nshs::Result<_>>()?;
    out.push_str(&format!("  emit {name} -> {results:?}\n"));
  }
  out.push_str(&format!(
    "seen by TypeScript: {}\n",
    vm.get_func::<(), String>("seenEvents")?.call(&mut vm, ())?
  ));
  drop(handlers);

  let declarations = vm.host_declarations();
  out.push_str("generated .d.ts (first 24 lines):\n");
  for line in declarations.lines().take(24) {
    out.push_str(&format!("  {line}\n"));
  }

  Ok(section("4. Rust extensions & callbacks", &out))
}
