use nshs::VmConfig;

use crate::{host, section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let source = ts_file("stdlib_demo.ts");
  let mut out = String::new();

  let mut vm = host::registry::full_vm(VmConfig::default())?;
  vm.load("stdlib_demo.ts", &source)?;
  vm.block_on_idle()?;

  for name in ["pathsAndOs", "cryptoAndZlib", "eventsAndArgs"] {
    let f = vm.get_func::<(), String>(name)?;
    out.push_str(&format!("{name}(): {}\n", f.call(&mut vm, ())?));
  }

  let dir = std::env::temp_dir().to_string_lossy().into_owned();
  vm.get_func::<(String,), ()>("startFilesAndUrl")?
    .call(&mut vm, (dir,))?;
  vm.block_on_idle()?;
  out.push_str(&format!(
    "filesAndUrl(): {}\n",
    vm.get_func::<(), String>("getFilesResult")?
      .call(&mut vm, ())?
  ));

  out.push_str(&format!(
    "registered TS modules: {}\n",
    vm.ts_modules().len()
  ));
  let names: Vec<&str> = vm
    .ts_modules()
    .into_iter()
    .map(|(n, _)| n)
    .filter(|n| n.starts_with("std:") || ["path", "fs", "crypto", "zlib"].contains(n))
    .take(10)
    .collect();
  out.push_str(&format!("sample module names: {names:?}\n"));

  Ok(section("10. Standard library extensions", &out))
}
