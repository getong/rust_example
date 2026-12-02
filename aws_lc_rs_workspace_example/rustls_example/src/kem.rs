use anyhow::{Context, Result, ensure};
use aws_lc_rs::kem::{self, Ciphertext, DecapsulationKey, EncapsulationKey};

pub fn run() -> Result<()> {
  println!("\n[ML-KEM / FIPS 203：独立密钥封装]");
  for (name, algorithm) in [
    ("ML-KEM-512", &kem::ML_KEM_512),
    ("ML-KEM-768", &kem::ML_KEM_768),
    ("ML-KEM-1024", &kem::ML_KEM_1024),
  ] {
    let private_key = DecapsulationKey::generate(algorithm)
      .with_context(|| format!("{name} 生成解封装密钥失败"))?;
    let public_key = private_key.encapsulation_key()?;
    let public_bytes = public_key.key_bytes()?;
    let peer_key = EncapsulationKey::new(algorithm, public_bytes.as_ref())?;
    let (ciphertext, sender_secret) = peer_key.encapsulate()?;
    let receiver_secret = private_key.decapsulate(Ciphertext::from(ciphertext.as_ref()))?;
    ensure!(
      sender_secret.as_ref() == receiver_secret.as_ref(),
      "{name} 双方共享秘密不一致"
    );

    let mut modified = ciphertext.as_ref().to_vec();
    modified[0] ^= 1;
    let rejected_secret = private_key.decapsulate(Ciphertext::from(modified.as_slice()))?;
    ensure!(
      rejected_secret.as_ref() != sender_secret.as_ref(),
      "{name} 被篡改密文产生了原共享秘密"
    );
    ensure!(
      private_key
        .decapsulate(Ciphertext::from(&modified[.. modified.len() - 1]))
        .is_err(),
      "{name} 接受了错误长度的密文"
    );
    println!(
      "  {name}: 公钥={} B，密文={} B，共享秘密={} B；一致性、隐式拒绝、长度检查通过",
      public_bytes.as_ref().len(),
      ciphertext.as_ref().len(),
      sender_secret.as_ref().len()
    );
  }
  Ok(())
}
