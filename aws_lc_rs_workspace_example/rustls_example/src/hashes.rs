use std::fmt::Write;

use anyhow::{Result, ensure};
use aws_lc_rs::digest;
use sha3::{
  Shake128, Shake256,
  digest::{ExtendableOutput, Update, XofReader},
};

pub fn run() -> Result<()> {
  println!("\n[SHA-3 / SHAKE / FIPS 202：消息 abc 的已知答案检查]");
  for (name, algorithm, expected) in [
    (
      "SHA3-256",
      &digest::SHA3_256,
      "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532",
    ),
    (
      "SHA3-384",
      &digest::SHA3_384,
      concat!(
        "ec01498288516fc926459f58e2c6ad8df9b473cb0fc08c2596da7cf0e49be4b2",
        "98d88cea927ac7f539f1edf228376d25"
      ),
    ),
    (
      "SHA3-512",
      &digest::SHA3_512,
      concat!(
        "b751850b1a57168a5693cd924b6b096e08f621827444f70d884f5d0240d2712e",
        "10e116e9192af3c91a7ec57647e3934057340b4cf408d5a56592f8274eec53f0"
      ),
    ),
  ] {
    let result = digest::digest(algorithm, b"abc");
    let mut streaming = digest::Context::new(algorithm);
    streaming.update(b"a");
    streaming.update(b"bc");
    ensure!(
      result.as_ref() == streaming.finish().as_ref(),
      "{name} 流式计算不一致"
    );
    let encoded = hex(result.as_ref())?;
    ensure!(encoded == expected, "{name} 已知答案不匹配");
    println!("  {name} (aws-lc-rs): {encoded}");
  }

  let mut shake128 = Shake128::default();
  shake128.update(b"abc");
  let mut output128 = [0; 32];
  shake128.finalize_xof().read(&mut output128);
  let encoded128 = hex(&output128)?;
  ensure!(
    encoded128 == "5881092dd818bf5cf8a3ddb793fbcba74097d5c526a6d35f97b83351940f2cc8",
    "SHAKE128 已知答案不匹配"
  );

  let mut shake256 = Shake256::default();
  shake256.update(b"a");
  shake256.update(b"bc");
  let mut output256 = [0; 64];
  let mut reader = shake256.finalize_xof();
  reader.read(&mut output256[.. 32]);
  reader.read(&mut output256[32 ..]);
  let encoded256 = hex(&output256)?;
  ensure!(
    encoded256
      == concat!(
        "483366601360a8771c6863080cc4114d8db44530f8f1e1ee4f94ea37e78b5739",
        "d5a15bef186a5386c75744c0527e1faa9f8726e462a12a4feb06bd8801e751e4"
      ),
    "SHAKE256 已知答案不匹配"
  );
  println!("  SHAKE128 / 32 B (RustCrypto): {encoded128}");
  println!("  SHAKE256 / 64 B (RustCrypto，分段读取 XOF): {encoded256}");
  Ok(())
}

fn hex(bytes: &[u8]) -> Result<String> {
  let mut output = String::with_capacity(bytes.len() * 2);
  for byte in bytes {
    write!(output, "{byte:02x}")?;
  }
  Ok(output)
}
