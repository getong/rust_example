use mainline::{Id, MutableItem, SigningKey};
use n0_error::Result;

use crate::parsing::parse_secret_key;

const DEFAULT_CLUSTER_SALT: &[u8] = b"iroh-mainline-kad/v0";

#[derive(Debug, Clone)]
pub struct ClusterIdentity {
  signer: SigningKey,
  salt: Vec<u8>,
}

impl ClusterIdentity {
  pub fn from_secret_hex(secret_hex: Option<&str>, salt: impl Into<Vec<u8>>) -> Result<Self> {
    let secret_hex = secret_hex.ok_or_else(|| {
      n0_error::anyerr!(
        "--cluster-secret is required; supply a random 32-byte seed as 64 hex characters"
      )
    })?;
    let bytes = parse_secret_key(secret_hex)?;

    Ok(Self {
      signer: SigningKey::from_bytes(&bytes),
      salt: salt.into(),
    })
  }

  pub fn public_key(&self) -> [u8; 32] {
    self.signer.verifying_key().to_bytes()
  }

  pub fn salt(&self) -> &[u8] {
    &self.salt
  }

  pub fn target(&self) -> Id {
    MutableItem::target_from_key(&self.public_key(), Some(&self.salt))
  }

  pub(crate) fn signer(&self) -> SigningKey {
    self.signer.clone()
  }
}

impl Default for ClusterIdentity {
  fn default() -> Self {
    Self {
      signer: SigningKey::from_bytes(&iroh::SecretKey::generate().to_bytes()),
      salt: DEFAULT_CLUSTER_SALT.to_vec(),
    }
  }
}

pub fn default_cluster_salt() -> Vec<u8> {
  DEFAULT_CLUSTER_SALT.to_vec()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn missing_cluster_secret_is_rejected() {
    assert!(ClusterIdentity::from_secret_hex(None, default_cluster_salt()).is_err());
  }

  #[test]
  fn local_demo_identities_are_independent() {
    let first = ClusterIdentity::default();
    let second = ClusterIdentity::default();
    assert_ne!(first.public_key(), second.public_key());
    assert_ne!(first.target(), second.target());
    assert_eq!(first.target(), first.clone().target());
  }
}
