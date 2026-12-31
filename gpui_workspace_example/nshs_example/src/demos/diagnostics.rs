use nshs::{Vm, VmConfig};

use crate::{section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let mut out = String::new();

  let mut vm = Vm::with_config(VmConfig::default());
  let broken = ts_file("errors.ts");
  let check = vm.check("errors.ts", &broken, &[])?;
  out.push_str(&format!(
    "errors.ts: has_errors={}, perf_report:\n{}\n",
    check.diagnostics.has_errors(),
    check.perf_report.trim_end()
  ));
  let rendered = vm.render(&check.diagnostics);
  for line in rendered.lines() {
    if line.contains("error[NSHS") || line.contains("errors.ts:") || line.contains("found") {
      out.push_str(&format!("  {line}\n"));
    }
  }

  let perf = ts_file("perf_notes.ts");
  let check = vm.check("perf_notes.ts", &perf, &[])?;
  out.push_str(&format!("perf_notes.ts report:\n{}", check.perf_report));
  out.push_str("perf notes:\n");
  for d in check.diagnostics.iter() {
    if d.is_perf() {
      out.push_str(&format!("  {} {}\n", d.code, d.message));
    }
  }
  out.push_str(&format!(
    "@nshs-allow silenced the perf report for allowedAny: {}\n",
    !check.perf_report.contains("allowedAny") && check.perf_report.contains("dynamicAny")
  ));

  let validation = ts_file("typed_validation.ts");
  vm.load("typed_validation.ts", &validation)?;
  for name in [
    "parseValid",
    "parseInvalid",
    "parsePrimitives",
    "checkedCasts",
  ] {
    let f = vm.get_func::<(), String>(name)?;
    out.push_str(&format!("{name}(): {}\n", f.call(&mut vm, ())?));
  }

  Ok(section("3. Diagnostics, perf report & runtime types", &out))
}
