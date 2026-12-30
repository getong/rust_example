use std::{env, path::PathBuf, process::Command};

fn main() {
  println!("cargo:rerun-if-changed=shaders");
  println!("cargo:rerun-if-env-changed=GLSLC");
  let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR"));
  let compiler = env::var_os("GLSLC").unwrap_or_else(|| "glslc".into());
  for name in [
    "scene.comp",
    "reaction.comp",
    "particles.comp",
    "bloom.comp",
    "fullscreen.vert",
    "composite.frag",
    "mesh.vert",
    "mesh.frag",
    "particles.vert",
    "particles.frag",
  ] {
    let status = Command::new(&compiler)
      .args(["--target-env=vulkan1.1", "-O", "-Ishaders"])
      .arg(format!("shaders/{name}"))
      .arg("-o")
      .arg(output.join(format!("{name}.spv")))
      .status()
      .unwrap_or_else(|error| {
        panic!("cannot run glslc: {error}. Install shaderc (brew install shaderc) or set GLSLC")
      });
    assert!(status.success(), "shader compilation failed: {name}");
  }
}
