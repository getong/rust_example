use std::{
  env, fs,
  net::{IpAddr, Ipv4Addr, SocketAddr},
  path::{Path, PathBuf},
  sync::Arc,
};

use anyhow::{Context, Result, bail};
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use rcgen::{
  BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
  KeyUsagePurpose, SignatureAlgorithm,
};
use rustls::{
  ClientConfig, RootCertStore, ServerConfig,
  crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs},
  pki_types::{CertificateDer, PrivatePkcs8KeyDer, pem::PemObject},
};

pub const DEFAULT_GROUP: &str = "x25519mlkem768";
pub const DEFAULT_AUTH: &str = "ml-dsa-65";

pub fn provider(group: &str) -> Result<Arc<CryptoProvider>> {
  let group: &'static dyn SupportedKxGroup = match group {
    "x25519mlkem768" => aws_lc_rs::kx_group::X25519MLKEM768,
    "secp256r1mlkem768" => aws_lc_rs::kx_group::SECP256R1MLKEM768,
    "mlkem768" => aws_lc_rs::kx_group::MLKEM768,
    "mlkem1024" => aws_lc_rs::kx_group::MLKEM1024,
    _ => bail!("不支持的 TLS_GROUP: {group}"),
  };
  let mut provider = aws_lc_rs::default_provider();
  provider.kx_groups = vec![group];
  provider.cipher_suites = vec![aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384];
  Ok(Arc::new(provider))
}

fn signature_algorithm(auth: &str) -> Result<&'static SignatureAlgorithm> {
  match auth {
    "ml-dsa-44" => Ok(&rcgen::PKCS_ML_DSA_44),
    "ml-dsa-65" => Ok(&rcgen::PKCS_ML_DSA_65),
    "ml-dsa-87" => Ok(&rcgen::PKCS_ML_DSA_87),
    "ecdsa" => Ok(&rcgen::PKCS_ECDSA_P256_SHA256),
    _ => bail!("不支持的 TLS_AUTH: {auth}"),
  }
}

fn server_config(group: &str, auth: &str) -> Result<(ServerConfig, String)> {
  let provider = provider(group)?;
  let algorithm = signature_algorithm(auth)?;
  let root_key = KeyPair::generate_for(algorithm)?;
  let mut root_params = CertificateParams::new(Vec::<String>::new())?;
  root_params
    .distinguished_name
    .push(DnType::CommonName, "Axum / Topcoat Post-Quantum Demo CA");
  root_params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
  root_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
  let root = root_params.self_signed(&root_key)?;
  let issuer = Issuer::new(root_params, root_key);

  let leaf_key = KeyPair::generate_for(algorithm)?;
  let mut leaf_params =
    CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into(), "::1".into()])?;
  leaf_params
    .distinguished_name
    .push(DnType::CommonName, "localhost");
  leaf_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
  leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
  let leaf = leaf_params.signed_by(&leaf_key, &issuer)?;

  let mut config = ServerConfig::builder_with_provider(provider)
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(
      vec![leaf.der().clone()],
      PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into(),
    )?;
  config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
  config.send_tls13_tickets = 0;
  Ok((config, root.pem()))
}

pub fn client_config(ca_path: &Path, group: &str) -> Result<ClientConfig> {
  let root = CertificateDer::from_pem_file(ca_path)
    .with_context(|| format!("无法读取 CA 证书: {}", ca_path.display()))?;
  let mut roots = RootCertStore::empty();
  roots.add(root)?;
  let mut config = ClientConfig::builder_with_provider(provider(group)?)
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_root_certificates(roots)
    .with_no_client_auth();
  config.resumption = rustls::client::Resumption::disabled();
  Ok(config)
}

pub async fn serve(name: &str, app: Router) -> Result<()> {
  let host: IpAddr = env::var("HOST")
    .unwrap_or_else(|_| Ipv4Addr::LOCALHOST.to_string())
    .parse()
    .context("HOST 必须是 IPv4 或 IPv6 地址")?;
  let port: u16 = env::var("PORT")
    .unwrap_or_else(|_| "3000".into())
    .parse()
    .context("PORT 必须是 0..=65535 的整数")?;
  let group = env::var("TLS_GROUP").unwrap_or_else(|_| DEFAULT_GROUP.into());
  let auth = env::var("TLS_AUTH").unwrap_or_else(|_| DEFAULT_AUTH.into());
  let ca_path = env::var_os("TLS_CA_OUT")
    .map(PathBuf::from)
    .unwrap_or_else(|| {
      Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("certs")
        .join(format!("{name}-ca.pem"))
    });
  let (config, root_pem) = server_config(&group, &auth)?;
  let listener =
    std::net::TcpListener::bind(SocketAddr::new(host, port)).context("无法绑定 HTTPS 监听地址")?;
  let address = listener.local_addr()?;
  if let Some(parent) = ca_path
    .parent()
    .filter(|parent| !parent.as_os_str().is_empty())
  {
    fs::create_dir_all(parent)?;
  }
  fs::write(&ca_path, root_pem)
    .with_context(|| format!("无法写入 CA 证书: {}", ca_path.display()))?;

  println!("{name} listening on https://{address}");
  println!("TLS 1.3 / {group} / {auth} / AES-256-GCM / aws-lc-rs");
  println!("演示 CA: {}（每次启动重新生成）", ca_path.display());
  axum_server::from_tcp_rustls(listener, RustlsConfig::from_config(Arc::new(config)))?
    .serve(app.into_make_service())
    .await
    .context("HTTPS 服务运行失败")
}
