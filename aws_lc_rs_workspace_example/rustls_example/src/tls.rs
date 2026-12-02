use std::{
  io::{Cursor, Read, Write},
  sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};
use rcgen::{
  BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
  KeyUsagePurpose, SignatureAlgorithm,
};
use rustls::{
  ClientConfig, ClientConnection, Connection, NamedGroup, ProtocolVersion, RootCertStore,
  ServerConfig, ServerConnection,
  crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs},
  pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
};

const GROUPS: &[(&str, &dyn SupportedKxGroup)] = &[
  ("x25519mlkem768", aws_lc_rs::kx_group::X25519MLKEM768),
  ("secp256r1mlkem768", aws_lc_rs::kx_group::SECP256R1MLKEM768),
  ("mlkem768", aws_lc_rs::kx_group::MLKEM768),
  ("mlkem1024", aws_lc_rs::kx_group::MLKEM1024),
];

const AUTHENTICATION: &[(&str, &SignatureAlgorithm)] = &[
  ("ml-dsa-44", &rcgen::PKCS_ML_DSA_44),
  ("ml-dsa-65", &rcgen::PKCS_ML_DSA_65),
  ("ml-dsa-87", &rcgen::PKCS_ML_DSA_87),
  ("ecdsa", &rcgen::PKCS_ECDSA_P256_SHA256),
];

struct Identity {
  root: CertificateDer<'static>,
  leaf: CertificateDer<'static>,
  private_key: PrivatePkcs8KeyDer<'static>,
}

pub fn run(group_name: Option<&str>, auth_name: Option<&str>) -> Result<()> {
  println!("\n[TLS 1.3：rustls + aws-lc-rs，真实握手及双向应用数据，内存传输]");
  if let (Some(group_name), Some(auth_name)) = (group_name, auth_name) {
    let group = GROUPS
      .iter()
      .find(|(name, _)| *name == group_name)
      .map(|(_, group)| *group)
      .with_context(|| format!("不支持的 TLS 密钥交换组: {group_name}"))?;
    let algorithm = AUTHENTICATION
      .iter()
      .find(|(name, _)| *name == auth_name)
      .map(|(_, algorithm)| *algorithm)
      .with_context(|| format!("不支持的 TLS 认证算法: {auth_name}"))?;
    let identity = make_identity(algorithm)?;
    run_case(group, auth_name, &identity)?;
  } else {
    for &(auth_name, algorithm) in &AUTHENTICATION[.. 3] {
      let identity = make_identity(algorithm)?;
      for &(_, group) in GROUPS {
        run_case(group, auth_name, &identity)?;
      }
    }
    let identity = make_identity(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    run_case(aws_lc_rs::kx_group::X25519MLKEM768, "ecdsa", &identity)?;
  }
  verify_rejections()?;
  Ok(())
}

fn make_identity(algorithm: &'static SignatureAlgorithm) -> Result<Identity> {
  let root_key = KeyPair::generate_for(algorithm)?;
  let mut root_params = CertificateParams::new(Vec::<String>::new())?;
  root_params
    .distinguished_name
    .push(DnType::CommonName, "Post-Quantum Demo CA");
  root_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
  root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
  let root = root_params.self_signed(&root_key)?;
  let issuer = Issuer::new(root_params, root_key);

  let leaf_key = KeyPair::generate_for(algorithm)?;
  let mut leaf_params = CertificateParams::new(vec!["localhost".into()])?;
  leaf_params
    .distinguished_name
    .push(DnType::CommonName, "localhost");
  leaf_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
  leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
  let leaf = leaf_params.signed_by(&leaf_key, &issuer)?;
  Ok(Identity {
    root: root.der().clone(),
    leaf: leaf.der().clone(),
    private_key: PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
  })
}

fn provider(group: &'static dyn SupportedKxGroup) -> Arc<CryptoProvider> {
  let mut provider = aws_lc_rs::default_provider();
  provider.kx_groups = vec![group];
  provider.cipher_suites = vec![aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384];
  Arc::new(provider)
}

fn connections(
  client_group: &'static dyn SupportedKxGroup,
  server_group: &'static dyn SupportedKxGroup,
  identity: &Identity,
  hostname: &'static str,
  trust_root: bool,
) -> Result<(Connection, Connection)> {
  let mut roots = RootCertStore::empty();
  if trust_root {
    roots.add(identity.root.clone())?;
  }
  let mut client_config = ClientConfig::builder_with_provider(provider(client_group))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_root_certificates(roots)
    .with_no_client_auth();
  client_config.resumption = rustls::client::Resumption::disabled();
  let mut server_config = ServerConfig::builder_with_provider(provider(server_group))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(
      vec![identity.leaf.clone()],
      identity.private_key.clone_key().into(),
    )?;
  server_config.send_tls13_tickets = 0;
  Ok((
    ClientConnection::new(Arc::new(client_config), ServerName::try_from(hostname)?)?.into(),
    ServerConnection::new(Arc::new(server_config))?.into(),
  ))
}

fn transfer(sender: &mut Connection, receiver: &mut Connection) -> Result<usize> {
  let mut wire = Vec::new();
  while sender.wants_write() {
    let written = sender.write_tls(&mut wire)?;
    ensure!(written > 0, "TLS 写入没有进展");
  }
  let length = wire.len();
  let mut cursor = Cursor::new(wire);
  while cursor.position() < length as u64 {
    let received = receiver.read_tls(&mut cursor)?;
    ensure!(received > 0, "TLS 读取没有进展");
    receiver.process_new_packets()?;
  }
  Ok(length)
}

fn handshake(client: &mut Connection, server: &mut Connection) -> Result<usize> {
  let mut transferred = 0;
  for _ in 0 .. 32 {
    let sent = transfer(client, server)? + transfer(server, client)?;
    transferred += sent;
    if !client.is_handshaking()
      && !server.is_handshaking()
      && !client.wants_write()
      && !server.wants_write()
    {
      return Ok(transferred);
    }
    ensure!(sent > 0, "TLS 握手停滞");
  }
  bail!("TLS 握手超过迭代上限")
}

fn negotiated_group(connection: &Connection) -> Result<NamedGroup> {
  connection
    .negotiated_key_exchange_group()
    .map(|group| group.name())
    .context("TLS 握手未报告密钥交换组")
}

fn run_case(
  group: &'static dyn SupportedKxGroup,
  auth_name: &str,
  identity: &Identity,
) -> Result<()> {
  let (mut client, mut server) = connections(group, group, identity, "localhost", true)?;
  let handshake_bytes = handshake(&mut client, &mut server)
    .with_context(|| format!("{:?} / {auth_name} 握手失败", group.name()))?;
  for connection in [&client, &server] {
    ensure!(
      connection.protocol_version() == Some(ProtocolVersion::TLSv1_3),
      "未协商到 TLS 1.3"
    );
    ensure!(
      negotiated_group(connection)? == group.name(),
      "密钥交换组发生回退"
    );
    ensure!(
      connection
        .negotiated_cipher_suite()
        .map(|suite| suite.suite())
        == Some(rustls::CipherSuite::TLS13_AES_256_GCM_SHA384),
      "未协商到 AES-256-GCM/SHA384"
    );
  }

  let request = b"request over post-quantum TLS";
  client.writer().write_all(request)?;
  transfer(&mut client, &mut server)?;
  let mut received_request = vec![0; request.len()];
  server.reader().read_exact(&mut received_request)?;
  ensure!(received_request == request, "TLS 服务端收到错误请求");

  let response = b"authenticated response over post-quantum TLS";
  server.writer().write_all(response)?;
  transfer(&mut server, &mut client)?;
  let mut received_response = vec![0; response.len()];
  client.reader().read_exact(&mut received_response)?;
  ensure!(received_response == response, "TLS 客户端收到错误响应");

  client.writer().write_all(b"tamper this TLS record")?;
  let mut corrupted = Vec::new();
  client.write_tls(&mut corrupted)?;
  let last_byte = corrupted.last_mut().context("未生成加密 TLS 记录")?;
  *last_byte ^= 1;
  let mut cursor = Cursor::new(corrupted);
  server.read_tls(&mut cursor)?;
  ensure!(
    server.process_new_packets().is_err(),
    "TLS 接受了被篡改的记录"
  );

  println!(
    "  {:?} + {auth_name} CA/证书/握手签名 + TLS13_AES_256_GCM_SHA384：握手 {handshake_bytes} \
     B；双向数据与篡改拒绝通过",
    negotiated_group(&client)?
  );
  if auth_name == "ecdsa" {
    println!("    ECDSA 对照：密钥交换包含抗量子组件，身份认证仍是传统算法。");
  }
  Ok(())
}

fn verify_rejections() -> Result<()> {
  let identity = make_identity(&rcgen::PKCS_ML_DSA_65)?;
  let group = aws_lc_rs::kx_group::X25519MLKEM768;
  let (mut client, mut server) = connections(group, group, &identity, "wrong.example", true)?;
  ensure!(
    handshake(&mut client, &mut server).is_err(),
    "TLS 接受了错误主机名"
  );

  let (mut client, mut server) = connections(group, group, &identity, "localhost", false)?;
  ensure!(
    handshake(&mut client, &mut server).is_err(),
    "TLS 接受了不可信证书"
  );

  let (mut client, mut server) = connections(
    aws_lc_rs::kx_group::MLKEM768,
    aws_lc_rs::kx_group::MLKEM1024,
    &identity,
    "localhost",
    true,
  )?;
  ensure!(
    handshake(&mut client, &mut server).is_err(),
    "TLS 密钥交换组不相交时仍握手成功"
  );
  println!("  错误主机名、不可信 CA、无共同密钥交换组：均拒绝握手。");
  Ok(())
}
