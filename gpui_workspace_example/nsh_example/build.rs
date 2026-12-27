use std::{
  fs,
  path::{Path, PathBuf},
};

use nsh_bundler::BundleOptions;

fn main() {
  let dir = PathBuf::from(
    std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo provides CARGO_MANIFEST_DIR"),
  )
  .join("app");
  println!("cargo:rerun-if-changed={}", dir.display());
  let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR")).join("app");
  let release = std::env::var("PROFILE").is_ok_and(|profile| profile == "release");
  if let Err(message) = build(&dir.join("App.tsx"), &out, release) {
    eprintln!("{message}");
    std::process::exit(1);
  }
}

fn build(entry: &Path, out: &Path, release: bool) -> Result<(), String> {
  let ui_sets = vec![nsh_core::element::description::SetDescription::from(
    nsh_base::registry(),
  )];
  let bundle = nsh_bundler::bundle(&BundleOptions {
    entry: entry.to_path_buf(),
    minify: release,
    split: false,
    ui_sets: ui_sets.clone(),
    development: !release,
    ..Default::default()
  })
  .map_err(|error| error.plain)?;
  let _ = fs::remove_dir_all(out);
  let write = |name: &str, bytes: &[u8]| {
    let path = out.join(name);
    if let Some(dir) = path.parent() {
      fs::create_dir_all(dir).map_err(|error| format!("create {}: {error}", dir.display()))?;
    }
    fs::write(&path, bytes).map_err(|error| format!("write {}: {error}", path.display()))
  };
  write("bundle.js", bundle.code.as_bytes())?;
  write(
    "bundle.js.map",
    bundle.source_map.as_deref().unwrap_or_default().as_bytes(),
  )?;
  let config = fs::read_to_string(entry.with_file_name("nsh.json"))
    .ok()
    .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok());
  let id = config
    .as_ref()
    .and_then(|component| component["id"].as_str())
    .ok_or("app/nsh.json needs an `id`")?;
  write(
    "app.json",
    serde_json::json!({ "id": id }).to_string().as_bytes(),
  )?;
  if let Some(capabilities) = &bundle.capabilities {
    write(
      "capabilities.json",
      capabilities.to_json().to_string().as_bytes(),
    )?;
  }
  let root = &bundle.asset_root;
  let imported = bundle.assets.iter().map(|rel| {
    let path = rel
      .components()
      .map(|component| component.as_os_str().to_string_lossy())
      .collect::<Vec<_>>()
      .join("/");
    (path, root.join(rel))
  });
  let shipped = ui_sets
    .iter()
    .flat_map(|set| &set.assets)
    .map(|file| (file.path.clone(), PathBuf::from(&file.source)));
  for (path, source) in imported.chain(shipped) {
    let bytes = fs::read(&source).map_err(|error| format!("read {}: {error}", source.display()))?;
    write(&format!("assets/{path}"), &bytes)?;
  }
  Ok(())
}
