use anyhow::{Result, ensure};
use aws_lc_rs::{
  aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
  rand::{SecureRandom, SystemRandom},
};

pub fn run() -> Result<()> {
  println!("\n[AES-256-GCM：对称认证加密]");
  let random = SystemRandom::new();
  let mut key_bytes = [0; 32];
  let mut nonce_bytes = [0; 12];
  random.fill(&mut key_bytes)?;
  random.fill(&mut nonce_bytes)?;
  let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key_bytes)?);
  let message = b"AES-256-GCM protects the application payload";
  let associated_data = b"rustls-example:aead:v1";
  let mut ciphertext = message.to_vec();
  key.seal_in_place_append_tag(
    Nonce::assume_unique_for_key(nonce_bytes),
    Aad::from(associated_data.as_slice()),
    &mut ciphertext,
  )?;

  let mut received = ciphertext.clone();
  let plaintext = key.open_in_place(
    Nonce::assume_unique_for_key(nonce_bytes),
    Aad::from(associated_data.as_slice()),
    &mut received,
  )?;
  ensure!(plaintext == message, "AES-256-GCM 解密内容不一致");

  let mut tampered = ciphertext.clone();
  tampered[0] ^= 1;
  ensure!(
    key
      .open_in_place(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(associated_data.as_slice()),
        &mut tampered,
      )
      .is_err(),
    "AES-256-GCM 接受了被篡改的密文"
  );
  let mut wrong_aad = ciphertext.clone();
  ensure!(
    key
      .open_in_place(
        Nonce::assume_unique_for_key(nonce_bytes),
        Aad::from(b"wrong context".as_slice()),
        &mut wrong_aad,
      )
      .is_err(),
    "AES-256-GCM 接受了错误的 AAD"
  );
  println!(
    "  密钥=256 bit，nonce=96 bit，tag=128 bit，密文含 tag={} B；解密、篡改和 AAD 检查通过",
    ciphertext.len()
  );
  Ok(())
}
