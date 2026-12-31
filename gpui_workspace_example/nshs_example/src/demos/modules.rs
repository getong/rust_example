use nshs::{driver, SourceMap, Vm, VmConfig};

use crate::{host, section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let mut out = String::new();

  let mut vm = host::registry::new_vm(VmConfig::default());
  vm.register_ts_module("virtual:config", "export const APP = \"nshs-showcase\";")?;
  vm.add_source("models.ts", &ts_file("multi/models.ts"))?;
  vm.add_source("format.ts", &ts_file("multi/format.ts"))?;

  let main = ts_file("multi/main.ts");
  vm.load("main.ts", &main)?;
  let run = vm.get_func::<(), String>("run")?;
  out.push_str(&format!(
    "multi-file import run(): {}\n",
    run.call(&mut vm, ())?
  ));

  let mut vm = Vm::new();
  vm.register_ts_module(
    "virtual:greeter",
    "export function hi(s: string): string { return `hi, ${s}`; }",
  )?;
  vm.load(
    "use_virtual.ts",
    r#"
import { hi } from "virtual:greeter";
export function run(): string { return hi("virtual module"); }
"#,
  )?;
  out.push_str(&format!(
    "virtual TS module: {}\n",
    vm.get_func::<(), String>("run")?.call(&mut vm, ())?
  ));

  let vm = host::registry::new_vm(VmConfig::default());
  let dts = vm.host_declarations();
  let mut sources = SourceMap::new();
  let decl_file = sources.add("host.d.ts", dts);
  let (hosts, diags) = driver::host_declarations(&sources, decl_file);
  out.push_str(&format!(
    "host declarations round-trip: {} signature(s), {} diagnostics\n",
    hosts.len(),
    diags.len()
  ));
  let file = sources.add(
    "use_hosts.ts",
    r#"
import { clamp, byteLen } from "host:math";
import { Rect } from "host:shapes";
const n: number = clamp(byteLen("ok"), 0, 10);
const r = new Rect(n, 2);
const area: number = r.area();
"#,
  );
  let check = driver::check(&mut sources, file, &hosts);
  out.push_str(&format!("valid script diagnostics: {}\n", check.is_empty()));
  let bad_file = sources.add(
    "bad_host.ts",
    "import { clamp } from \"host:math\"; const s: string = clamp(1, 0, 2);",
  );
  let bad = driver::check(&mut sources, bad_file, &hosts);
  out.push_str(&format!(
    "bad script diagnostics: {}\n",
    sources.render_all(&bad).lines().next().unwrap_or("")
  ));

  Ok(section("11. Modules, imports & .d.ts declarations", &out))
}
