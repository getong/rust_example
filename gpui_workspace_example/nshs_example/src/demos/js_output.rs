use std::path::PathBuf;

use nshs::{JsOptions, Vm};

use crate::{section, ts_file, DemoResult};

pub fn run() -> DemoResult {
  let mut out = String::new();

  let mut vm = Vm::new();
  let main = ts_file("multi/main.ts");
  vm.add_source("models.ts", &ts_file("multi/models.ts"))?;
  vm.add_source("format.ts", &ts_file("multi/format.ts"))?;
  let options = JsOptions {
    runtime: "nshs-runtime.js".into(),
    files: true,
    source_maps: true,
    ..JsOptions::default()
  };
  let program = vm.compile_js("main.ts", &main, &options)?;

  out.push_str(&format!("JS modules emitted: {}\n", program.modules.len()));
  for m in &program.modules {
    out.push_str(&format!(
      "  {} ({} bytes, source_map={}, imports={:?})\n",
      m.file,
      m.code.len(),
      m.map.is_some(),
      m.imports
    ));
  }

  let dir = std::env::temp_dir().join("nshs_example_js_output");
  let written = program.write(&dir)?;
  out.push_str(&format!("written to: {}\n", written.display()));
  let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?
    .map(|e| e.unwrap().path())
    .collect();
  files.sort();
  for f in &files {
    out.push_str(&format!(
      "  {:>9} B  {}\n",
      std::fs::metadata(f)?.len(),
      f.file_name().unwrap().to_string_lossy()
    ));
  }

  let root_code = std::fs::read_to_string(&written)?;
  out.push_str("main.ts as JavaScript (first 20 lines):\n");
  for line in root_code.lines().take(20) {
    out.push_str(&format!("  {line}\n"));
  }
  out.push_str(&format!(
    "runtime included: {}\n",
    !std::fs::read_to_string(dir.join("nshs-runtime.js"))?.is_empty()
  ));

  Ok(section("9. JavaScript output for the web", &out))
}
