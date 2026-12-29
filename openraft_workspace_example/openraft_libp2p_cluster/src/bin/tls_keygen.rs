use std::path::PathBuf;

use clap::Parser;
use openraft_libp2p_cluster::tls_security;

#[derive(Parser)]
#[command(about = "Generate a libp2p identity and rustls TLS certificate bundle")]
struct Opt {
  #[arg(
    long,
    help = "New output directory; existing directories are never overwritten"
  )]
  out: PathBuf,

  #[arg(
    long,
    help = "Import an existing libp2p protobuf private key to preserve its PeerId"
  )]
  key: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
  let opt = Opt::parse();
  let manifest = tls_security::generate_identity(&opt.out, opt.key.as_deref())?;
  println!("{}", sonic_rs::to_string_pretty(&manifest)?);
  Ok(())
}
