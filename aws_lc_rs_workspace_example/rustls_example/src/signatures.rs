use anyhow::{Context, Result, ensure};
use aws_lc_rs::signature::{self, KeyPair, PqdsaKeyPair, UnparsedPublicKey};

pub fn run() -> Result<()> {
  println!("\n[ML-DSA / FIPS 204：独立数字签名]");
  let message = b"post-quantum authenticated message";
  for (name, signing, verification) in [
    (
      "ML-DSA-44",
      &signature::ML_DSA_44_SIGNING,
      &signature::ML_DSA_44,
    ),
    (
      "ML-DSA-65",
      &signature::ML_DSA_65_SIGNING,
      &signature::ML_DSA_65,
    ),
    (
      "ML-DSA-87",
      &signature::ML_DSA_87_SIGNING,
      &signature::ML_DSA_87,
    ),
  ] {
    let original =
      PqdsaKeyPair::generate(signing).with_context(|| format!("{name} 密钥生成失败"))?;
    let pkcs8 = original.to_pkcs8v1()?;
    let key_pair = PqdsaKeyPair::from_pkcs8(signing, pkcs8.as_ref())?;
    let mut signature = vec![0; signing.signature_len()];
    let signature_length = key_pair.sign(message, &mut signature)?;
    signature.truncate(signature_length);
    let verifier = UnparsedPublicKey::new(verification, key_pair.public_key().as_ref());
    verifier.verify(message, &signature)?;

    ensure!(
      verifier.verify(b"tampered message", &signature).is_err(),
      "{name} 接受了被篡改的消息"
    );
    let mut modified_signature = signature.clone();
    modified_signature[0] ^= 1;
    ensure!(
      verifier.verify(message, &modified_signature).is_err(),
      "{name} 接受了被篡改的签名"
    );
    let other_key = PqdsaKeyPair::generate(signing)?;
    ensure!(
      UnparsedPublicKey::new(verification, other_key.public_key().as_ref())
        .verify(message, &signature)
        .is_err(),
      "{name} 错误公钥验签成功"
    );
    println!(
      "  {name}: 公钥={} B，签名={} B；PKCS#8 往返、验签及三种拒绝检查通过",
      key_pair.public_key().as_ref().len(),
      signature.len()
    );
  }
  Ok(())
}
