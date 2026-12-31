use nshs::{Error, Type, Vm, VmConfig};

use crate::{host, section, DemoResult};

const INLINE: &str = r#"
export function add(a: number, b: number): number { return a + b; }
export function scale(x: number, k: number): number { return x * k; }
export function greet(name: string): string { return `hello, ${name}`; }
export function isBig(n: number): boolean { return n > 1000; }
export function nothing(): void {}
function hidden(): number { return 1; }
"#;

pub fn run() -> DemoResult {
  let mut out = String::new();

  let mut vm = Vm::new();
  vm.load("api.ts", INLINE)?;

  let add = vm.get_func::<(i32, i32), i32>("add")?;
  let scale = vm.get_func::<(f64, f32), f64>("scale")?;
  let greet = vm.get_func::<(String,), String>("greet")?;
  let is_big = vm.get_func::<(i64,), bool>("isBig")?;
  let nothing = vm.get_func::<(), ()>("nothing")?;

  out.push_str(&format!(
    "add(40, 2) = {}; add(MAX, 1) = {}\n",
    add.call(&mut vm, (40, 2))?,
    add.call(&mut vm, (i32::MAX, 1))?
  ));
  out.push_str(&format!(
    "scale(1.5, 2.0) = {}\n",
    scale.call(&mut vm, (1.5, 2.0))?
  ));
  out.push_str(&format!(
    "greet(\"nsh\") = {}\n",
    greet.call(&mut vm, ("nsh".into(),))?
  ));
  out.push_str(&format!(
    "isBig(5000) = {}, isBig(5) = {}\n",
    is_big.call(&mut vm, (5000,))?,
    is_big.call(&mut vm, (5,))?
  ));
  nothing.call(&mut vm, ())?;

  match vm.get_func::<(String, f64), f64>("add") {
    Err(e) => out.push_str(&format!("wrong signature -> {e}\n")),
    Ok(_) => return Err("expected a signature error".into()),
  }
  match vm.get_func::<(), i32>("hidden") {
    Err(e) => out.push_str(&format!("non-exported function -> {e}\n")),
    Ok(_) => return Err("expected a not-found error".into()),
  }

  let compile_err = vm.load("bad.ts", "let x: number = \"a\";").unwrap_err();
  if let Error::Compile { rendered, .. } = compile_err {
    out.push_str(&format!("compile error:\n{rendered}"));
  }

  let mut vm = Vm::new();
  vm.register_extension(nshs::modules::process::entry)?;
  vm.register_fn("twice", &[Type::Str], Type::Str, |cx, args| {
    let s = cx.str(args[0]).repeat(2);
    Ok(cx.alloc_str(&s))
  })?;
  vm.register_fn("fail", &[], Type::Void, |_, _| {
    Err(nshs::RuntimeError::host("boom"))
  })?;
  vm.set_args(vec!["nshs-example".into(), "arg-one".into()]);
  vm.set_console(|is_error, msg| {
    println!("[console{}] {msg}", if is_error { ".error" } else { "" });
  });
  vm.load(
    "raw.ts",
    r#"
import process from "process";
console.log("argv=" + process.argv.slice(1).join(","));
export function run(): string { return twice("ab"); }
export function bad(): void { fail(); }
"#,
  )?;
  let run = vm.get_func::<(), String>("run")?;
  out.push_str(&format!(
    "raw host function twice(\"ab\") = {}\n",
    run.call(&mut vm, ())?
  ));
  let bad = vm.get_func::<(), ()>("bad")?;
  match bad.call(&mut vm, ()) {
    Err(Error::Runtime(e)) => out.push_str(&format!(
      "host error -> {} at {}\n",
      e.message,
      e.stack.join(", ")
    )),
    other => return Err(format!("expected runtime error, got {other:?}").into()),
  }
  let timings = vm.load_timings();
  out.push_str(&format!(
    "timings: compile {:.2}ms, jit {:.2}ms, init {:.2}ms, native functions: {}\n",
    timings.compile.as_secs_f64() * 1000.0,
    timings.jit.as_secs_f64() * 1000.0,
    timings.init.as_secs_f64() * 1000.0,
    vm.native_functions(),
  ));
  out.push_str(&format!(
    "console warnings: {} diagnostic(s)\n",
    vm.warnings().len()
  ));

  let full = host::registry::new_vm(VmConfig::default());
  let declaration = full.host_declarations();
  out.push_str(&format!(
    "registered host modules appear in .d.ts: {}\n",
    declaration.contains("declare module \"host:math\"")
      && declaration.contains("declare module \"host:shapes\"")
  ));

  Ok(section("1. Embedding & typed calls", &out))
}
