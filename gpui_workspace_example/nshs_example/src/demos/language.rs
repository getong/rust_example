use nshs::{Vm, VmConfig};

use crate::{section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let source = ts_file("language_showcase.ts");
  let mut out = String::new();
  for jit in [true, false] {
    let mut vm = Vm::with_config(VmConfig {
      jit,
      ..VmConfig::default()
    });
    vm.load("language_showcase.ts", &source)?;

    let names = [
      "runBasics",
      "runGenerics",
      "runUnions",
      "runControlFlow",
      "runBuiltins",
    ];
    let mode = if jit { "JIT" } else { "interpreter" };
    out.push_str(&format!("[{mode}]\n"));
    for name in names {
      let f = vm.get_func::<(), String>(name)?;
      out.push_str(&format!("  {name}(): {}\n", f.call(&mut vm, ())?));
    }
  }
  Ok(section("2. TypeScript language features", &out))
}
