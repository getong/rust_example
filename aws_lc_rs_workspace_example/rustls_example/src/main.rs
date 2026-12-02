mod hashes;
mod kem;
mod signatures;
mod symmetric;
mod tls;

use anyhow::{Result, bail};

fn main() -> Result<()> {
  let arguments: Vec<String> = std::env::args().skip(1).collect();
  match arguments.first().map(String::as_str).unwrap_or("all") {
    "all" if arguments.len() <= 1 => {
      kem::run()?;
      signatures::run()?;
      symmetric::run()?;
      hashes::run()?;
      tls::run(None, None)?;
    }
    "tls" if arguments.len() == 1 => tls::run(None, None)?,
    "tls" if arguments.len() == 3 => {
      tls::run(Some(&arguments[1]), Some(&arguments[2]))?;
    }
    "kem" if arguments.len() == 1 => kem::run()?,
    "sign" if arguments.len() == 1 => signatures::run()?,
    "aead" if arguments.len() == 1 => symmetric::run()?,
    "hash" if arguments.len() == 1 => hashes::run()?,
    "help" | "--help" | "-h" if arguments.len() == 1 => print_help(),
    _ => {
      print_help();
      bail!("无效命令或参数，请参考上面的用法");
    }
  }
  Ok(())
}

fn print_help() {
  println!(
    "用法: cargo run -p rustls_example -- [all|tls|kem|sign|aead|hash]\n单独运行 TLS 组合: cargo \
     run -p rustls_example -- tls <group> <auth>\ngroup: x25519mlkem768 | secp256r1mlkem768 | \
     mlkem768 | mlkem1024\nauth: ml-dsa-44 | ml-dsa-65 | ml-dsa-87 | ecdsa\n默认 all；tls \
     默认验证 4 种密钥交换 × 3 种 ML-DSA 身份认证，及 ECDSA 对照"
  );
}
