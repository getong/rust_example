use std::{env, path::Path, process::Command};

fn run_bun(root: &Path, arguments: &[&str]) {
  let status = Command::new("bun")
    .args(arguments)
    .current_dir(root)
    .env("NODE_ENV", "development")
    .status()
    .unwrap_or_else(|error| panic!("could not run Bun: {error}; install Bun and add it to PATH"));
  assert!(
    status.success(),
    "bun {} failed: {status}",
    arguments.join(" ")
  );
}

fn main() {
  for input in ["frontend", "package.json", "bun.lock", "tsconfig.json"] {
    println!("cargo:rerun-if-changed={input}");
  }
  println!("cargo:rerun-if-env-changed=PATH");
  let root = env::var("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR");
  let root = Path::new(&root);
  let output = Path::new(&env::var("OUT_DIR").expect("Cargo sets OUT_DIR")).join("app.js");
  run_bun(root, &["install", "--frozen-lockfile", "--ignore-scripts"]);
  run_bun(root, &["run", "typecheck"]);
  run_bun(
    root,
    &[
      "build",
      "frontend/app.ts",
      "--target=browser",
      "--format=esm",
      "--sourcemap=inline",
      "--outfile",
      output.to_str().expect("build output path is UTF-8"),
    ],
  );
}
