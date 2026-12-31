use nshs::{generate_rust_bindings, CompiledModule, Vm, VmConfig};

use crate::{section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let source = ts_file("binary_module.ts");
  let mut out = String::new();

  let mut compiler = Vm::new();
  let compiled = compiler.compile("binary_module.ts", &source)?;
  let bytes = compiled.to_bytes()?;
  out.push_str(&format!(
    "compile: {} bytes, has_mir={}, is_nshsc={}\n",
    bytes.len(),
    compiled.has_mir(),
    CompiledModule::is_nshsc(&bytes)
  ));
  out.push_str("export signatures:\n");
  for exp in compiled.exports() {
    out.push_str(&format!(
      "  {}: {:?} => {:?}\n",
      exp.name, exp.params, exp.ret
    ));
  }

  let bindings = generate_rust_bindings("BinaryModule", &compiled);
  out.push_str(&format!("bindgen ({} lines):\n", bindings.lines().count()));
  for line in bindings.lines().take(18) {
    out.push_str(&format!("  {line}\n"));
  }

  for jit in [true, false] {
    let mut vm = Vm::with_config(VmConfig {
      jit,
      ..VmConfig::default()
    });
    vm.load_bytes(&bytes)?;
    vm.block_on_idle()?;
    let add = vm.get_func::<(i32, i32), i32>("add")?;
    let greet = vm.get_func::<(String,), String>("greet")?;
    let big = vm.get_func::<(i32,), bool>("isBig")?;
    let first = vm.get_func::<(Vec<f64>,), Option<i32>>("firstOrNull")?;
    let totals = vm.get_func::<(String, f64), String>("totals")?;
    let words = vm.get_func::<(String,), i32>("wordCount")?;
    let double = vm.get_func::<(Vec<i32>,), Vec<i32>>("double")?;
    out.push_str(&format!(
      "jit={jit}: add={}, greet={}, isBig={}, firstOrNull={:?}, totals={}, words={}, double={:?}\n",
      add.call(&mut vm, (20, 22))?,
      greet.call(&mut vm, ("nsh".into(),))?,
      big.call(&mut vm, (5000,))?,
      first.call(&mut vm, (vec![2.0, 4.0],))?,
      totals.call(
        &mut vm,
        (
          r#"[{"sku":"a","price":10,"qty":2},{"sku":"b","price":5,"qty":1}]"#.into(),
          0.1
        )
      )?,
      words.call(&mut vm, ("one two   three".into(),))?,
      double.call(&mut vm, (vec![1, 2, 3],))?,
    ));
  }

  let mut slim = compiled;
  slim.strip_mir();
  let slim_bytes = slim.to_bytes()?;
  let mut vm = Vm::with_config(VmConfig::default());
  vm.load_compiled(&slim)?;
  let add = vm.get_func::<(i32, i32), i32>("add")?;
  out.push_str(&format!(
    "stripped MIR: full={} B, slim={} B, add(7,8)={}\n",
    bytes.len(),
    slim_bytes.len(),
    add.call(&mut vm, (7, 8))?
  ));

  match CompiledModule::from_bytes(&bytes[.. bytes.len() - 3]) {
    Err(e) => out.push_str(&format!("truncated binary rejected: {e}\n")),
    Ok(_) => return Err("truncated binary was accepted".into()),
  }

  Ok(section("8. Ahead-of-time binaries & bindgen", &out))
}
