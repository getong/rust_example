use std::{env, error::Error, fs, io, path::Path, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
  println!("cargo:rerun-if-changed=proto/todo.proto");

  let output_directory = env::var("OUT_DIR")?;
  let output_path = Path::new(&output_directory);
  let descriptor_path = output_path.join("todo_descriptor.bin");

  let status = Command::new("protoc")
    .arg("--proto_path=proto")
    .arg("--include_imports")
    .arg(format!(
      "--descriptor_set_out={}",
      descriptor_path.display()
    ))
    .arg("todo.proto")
    .status()?;
  if !status.success() {
    return Err(io::Error::other("protoc failed to compile proto/todo.proto").into());
  }

  let descriptors: protobuf::descriptor::FileDescriptorSet =
    protobuf::parse_from_bytes(&fs::read(&descriptor_path)?)?;
  let inputs = ["todo.proto".to_owned()];
  protobuf_codegen::gen_and_write(
    descriptors.get_file(),
    &inputs,
    output_path,
    &Default::default(),
  )?;
  for generated in grpc_compiler::codegen::r#gen(descriptors.get_file(), &inputs) {
    fs::write(output_path.join(generated.name), generated.content)?;
  }

  fs::write(
    output_path.join("mod.rs"),
    "pub mod todo;\npub mod todo_grpc;\n",
  )?;

  Ok(())
}
