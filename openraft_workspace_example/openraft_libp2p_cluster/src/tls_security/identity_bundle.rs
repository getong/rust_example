use std::{fs, io::Write, path::Path};

use anyhow::{Context, ensure};
use libp2p::{PeerId, identity, tls};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct IdentityManifest {
  pub version: u32,
  pub peer_id: String,
  pub identity_algorithm: String,
  pub certificate_algorithm: String,
  pub preferred_key_exchange: String,
}

fn read_key(path: &Path) -> anyhow::Result<identity::Keypair> {
  let encoded = fs::read(path).with_context(|| format!("read identity key {}", path.display()))?;
  identity::Keypair::from_protobuf_encoding(&encoded).context("decode identity private key")
}

pub fn generate_identity(
  output: &Path,
  existing_key: Option<&Path>,
) -> anyhow::Result<IdentityManifest> {
  let key = match existing_key {
    Some(path) => read_key(path)?,
    None => identity::Keypair::generate_ed25519(),
  };
  ensure!(
    key.clone().try_into_ed25519().is_ok(),
    "TLS identity bundles require an Ed25519 identity"
  );
  let (certificate, private_key) =
    tls::certificate::generate(&key).context("generate libp2p TLS certificate")?;
  let manifest = IdentityManifest {
    version: 1,
    peer_id: PeerId::from(key.public()).to_string(),
    identity_algorithm: "Ed25519".into(),
    certificate_algorithm: "ECDSA_P256_SHA256".into(),
    preferred_key_exchange: "X25519MLKEM768".into(),
  };
  let mut directory = fs::DirBuilder::new();
  #[cfg(unix)]
  {
    use std::os::unix::fs::DirBuilderExt;
    directory.mode(0o700);
  }
  directory.create(output).with_context(|| {
    format!(
      "create new identity directory {}; choose a new directory if it already exists",
      output.display()
    )
  })?;
  write_new(&output.join("node.key"), &key.to_protobuf_encoding()?, true)?;
  write_new(
    &output.join("node.pub"),
    &key.public().encode_protobuf(),
    false,
  )?;
  write_new(&output.join("tls-cert.der"), certificate.as_ref(), false)?;
  write_new(&output.join("tls-key.der"), private_key.secret_der(), true)?;
  write_new(
    &output.join("identity.json"),
    &sonic_rs::to_vec_pretty(&manifest)?,
    false,
  )?;
  Ok(manifest)
}

fn write_new(path: &Path, bytes: &[u8], private: bool) -> anyhow::Result<()> {
  let mut options = fs::OpenOptions::new();
  options.write(true).create_new(true);
  #[cfg(unix)]
  {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(if private { 0o600 } else { 0o644 });
  }
  let mut file = options
    .open(path)
    .with_context(|| format!("create identity file {}", path.display()))?;
  file.write_all(bytes).context("write identity file")?;
  file.sync_all().context("sync identity file")
}

pub(super) fn load_identity(
  bundle: &Path,
  override_key: Option<&Path>,
) -> anyhow::Result<identity::Keypair> {
  let manifest: IdentityManifest = sonic_rs::from_slice(
    &fs::read(bundle.join("identity.json")).context("read identity bundle manifest")?,
  )?;
  ensure!(
    manifest.version == 1,
    "unsupported TLS identity bundle version"
  );
  let identity = read_key(&bundle.join("node.key"))?;
  let public = identity::PublicKey::try_decode_protobuf(
    &fs::read(bundle.join("node.pub")).context("read identity public key")?,
  )
  .context("decode identity public key")?;
  ensure!(
    public == identity.public(),
    "bundle public key does not match node.key"
  );
  ensure!(
    PeerId::from(public).to_string() == manifest.peer_id,
    "bundle PeerId does not match public key"
  );
  if let Some(path) = override_key {
    let provided = read_key(path)?;
    ensure!(
      provided.public() == identity.public(),
      "--key does not match --tls-identity"
    );
  }
  Ok(identity)
}
