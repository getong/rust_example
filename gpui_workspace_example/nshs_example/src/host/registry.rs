//! One place that builds a fully equipped `Vm`: host functions, host
//! modules, host classes, per-VM data and the optional standard library
//! extensions.

use nshs::{modules, Vm, VmConfig};

use crate::host::{async_io, iter, math, shapes, state};

pub fn new_vm(config: VmConfig) -> Vm {
  let mut vm = Vm::with_config(config);
  register_host(&mut vm);
  vm
}

pub fn register_host(vm: &mut Vm) {
  vm.register_module(math::math::module()).expect("host:math");
  vm.register_module(shapes::shapes::module())
    .expect("host:shapes");
  vm.register_module(iter::module()).expect("host:iter");
  vm.register_module(async_io::module()).expect("host:async");
  vm.register_module(state::ledger_module())
    .expect("host:state");
  state::register_raw_globals(vm).expect("raw globals");
  vm.set_data(iter::Handlers::default());
  vm.set_data(String::from(">> "));
  vm.set_args(vec![
    "nshs-example".into(),
    "--demo".into(),
    "showcase".into(),
  ]);
}

pub fn register_std(vm: &mut Vm) -> nshs::Result<()> {
  for entry in [
    modules::path::entry,
    modules::os::entry,
    modules::fs::entry,
    modules::process::entry,
    modules::crypto::entry,
    modules::zlib::entry,
    modules::net::entry,
  ] {
    vm.register_extension(entry)?;
  }
  Ok(())
}

pub fn full_vm(config: VmConfig) -> nshs::Result<Vm> {
  let mut vm = new_vm(config);
  register_std(&mut vm)?;
  Ok(vm)
}
