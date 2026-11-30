use aws_lc_rs_blake2s_256_example::{EncryptedMessage, RecipientPublicKey, RecipientSecretKey};

fn main() -> Result<(), Box<dyn std::error::Error>> {
  let (secret, public) = RecipientSecretKey::generate()?;
  let sender_key = RecipientPublicKey::from_bytes(&public.to_bytes()?)?;
  let context = b"example/application/v1/message-1";
  let plaintext = "你好，抗量子加密！".as_bytes().to_vec();
  let encrypted = sender_key.seal(plaintext, context)?;
  let wire = encrypted.to_bytes();
  println!("ML-KEM-768 + BLAKE2s-256 + HKDF-SHA256 + AES-256-GCM");
  println!("密文长度：{} 字节", wire.len());
  let decrypted = secret.open(EncryptedMessage::from_bytes(&wire)?, context)?;
  println!("解密：{}", String::from_utf8(decrypted)?);
  Ok(())
}
