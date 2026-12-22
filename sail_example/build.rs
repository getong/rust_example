fn main() -> Result<(), Box<dyn std::error::Error>> {
  println!("cargo:rerun-if-changed=proto/spark/connect");
  tonic_prost_build::configure()
    .build_server(false)
    .compile_protos(&["proto/spark/connect/base.proto"], &["proto"])?;
  Ok(())
}
