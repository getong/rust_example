use std::time::Duration;

use nshs::{Error, ErrorKind, Vm, VmConfig};

use crate::{section, DemoResult};

const SRC: &str = r#"
export function fib(n: number): number {
  return n < 2 ? n : fib(n - 1) + fib(n - 2);
}
export function sum(n: number): number {
  let t = 0;
  for (let i = 0; i < n; i++) t += i;
  return t;
}
export function forever(): number {
  let i = 0;
  while (true) i++;
}
export function hog(): number {
  const keep: string[] = [];
  while (true) keep.push("block " + keep.length + " ........................................");
}
"#;

pub fn run() -> DemoResult {
  let mut out = String::new();
  out.push_str(&format!(
    "JIT available on this platform: {}\n",
    nshs::jit_available()
  ));

  for jit in [true, false] {
    let mut vm = Vm::with_config(VmConfig {
      jit,
      jit_lazy: false,
      ..VmConfig::default()
    });
    vm.load("engines.ts", SRC)?;
    let fib = vm.get_func::<(i32,), i32>("fib")?;
    let sum = vm.get_func::<(i32,), i32>("sum")?;
    let a = fib.call(&mut vm, (22,))?;
    let b = sum.call(&mut vm, (50_000,))?;
    let (native, interpreted) = vm.function_tiers();
    out.push_str(&format!(
      "jit={jit}: fib(22)={a}, sum(50000)={b}, native={:?}, interpreted={:?}\n",
      native, interpreted
    ));
  }

  // Ahead-of-time native compilation of every function.
  let mut compiler = Vm::new();
  let mut module = compiler.compile("engines.ts", SRC)?;
  compiler.make_native(&mut module, usize::MAX, &|_| 0)?;
  out.push_str(&format!(
    "make_native: {} bytes compiled\n",
    module.to_bytes()?.len()
  ));

  // Fuel: each loop iteration / call consumes one unit, and running out
  // cannot be caught by TypeScript.
  let mut vm = Vm::with_config(VmConfig {
    fuel: Some(10_000),
    ..VmConfig::default()
  });
  vm.load("engines.ts", SRC)?;
  let forever = vm.get_func::<(), i32>("forever")?;
  match forever.call(&mut vm, ()) {
    Err(Error::Runtime(e)) => out.push_str(&format!("fuel: {} ({:?})\n", e.message, e.kind)),
    other => return Err(format!("expected fuel error, got {other:?}").into()),
  }
  out.push_str(&format!("fuel left: {:?}\n", vm.fuel()));
  vm.set_fuel(100_000);
  let sum = vm.get_func::<(i32,), i32>("sum")?;
  out.push_str(&format!(
    "after refuel sum(100)={}\n",
    sum.call(&mut vm, (100,))?
  ));

  // Interrupt from another thread.
  let mut vm = Vm::with_config(VmConfig {
    interruptible: true,
    ..VmConfig::default()
  });
  vm.load("engines.ts", SRC)?;
  let handle = vm.interrupt_handle();
  let stopper = std::thread::spawn(move || {
    std::thread::sleep(Duration::from_millis(20));
    handle.interrupt();
  });
  let forever = vm.get_func::<(), i32>("forever")?;
  match forever.call(&mut vm, ()) {
    Err(Error::Runtime(e)) if e.kind == ErrorKind::Interrupted => {
      out.push_str(&format!("interrupt: {}\n", e.message))
    }
    other => return Err(format!("expected interrupt, got {other:?}").into()),
  }
  stopper.join().unwrap();

  // Heap limit stops runaway allocation.
  let mut vm = Vm::with_config(VmConfig {
    max_heap: Some(2 << 20),
    ..VmConfig::default()
  });
  vm.load("engines.ts", SRC)?;
  let hog = vm.get_func::<(), i32>("hog")?;
  match hog.call(&mut vm, ()) {
    Err(Error::Runtime(e)) => out.push_str(&format!("heap limit: {}\n", e.message)),
    other => return Err(format!("expected heap limit error, got {other:?}").into()),
  }

  // A host watch callback can enforce a wall-clock time budget.
  let mut vm = Vm::with_config(VmConfig {
    interruptible: true,
    ..VmConfig::default()
  });
  vm.load("engines.ts", SRC)?;
  let started = std::time::Instant::now();
  vm.set_watch(move || {
    if started.elapsed() > Duration::from_millis(10) {
      Some("time budget exceeded".into())
    } else {
      None
    }
  });
  let forever = vm.get_func::<(), i32>("forever")?;
  match forever.call(&mut vm, ()) {
    Err(Error::Runtime(e)) => out.push_str(&format!("watch: {}\n", e.message)),
    other => return Err(format!("expected watch error, got {other:?}").into()),
  }

  Ok(section("6. Execution engines & limits", &out))
}
