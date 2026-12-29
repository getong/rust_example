use std::{fs, io::Cursor};

use libp2p::{identity, tls};
use rustls::{ClientConnection, NamedGroup, ServerConnection, pki_types::ServerName};

use super::*;

fn options(bundle: &std::path::Path) -> TlsOpt {
  TlsOpt {
    tls_identity: Some(bundle.to_path_buf()),
    tls_require_post_quantum: true,
    ..Default::default()
  }
}

#[test]
fn bundle_preserves_imported_identity_and_does_not_overwrite() {
  let directory = tempfile::tempdir().unwrap();
  let original = identity::Keypair::generate_ed25519();
  let key_path = directory.path().join("original.key");
  fs::write(&key_path, original.to_protobuf_encoding().unwrap()).unwrap();
  let bundle = directory.path().join("bundle");
  let manifest = generate_identity(&bundle, Some(&key_path)).unwrap();
  assert_eq!(
    manifest.peer_id,
    PeerId::from(original.public()).to_string()
  );
  assert_eq!(manifest.preferred_key_exchange, "X25519MLKEM768");
  let loaded = options(&bundle).load_identity(None).unwrap();
  assert_eq!(loaded.public(), original.public());
  let before = fs::read(bundle.join("node.key")).unwrap();
  assert!(generate_identity(&bundle, None).is_err());
  assert_eq!(fs::read(bundle.join("node.key")).unwrap(), before);
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
      fs::metadata(&bundle).unwrap().permissions().mode() & 0o777,
      0o700
    );
    for filename in ["node.key", "tls-key.der"] {
      assert_eq!(
        fs::metadata(bundle.join(filename))
          .unwrap()
          .permissions()
          .mode()
          & 0o777,
        0o600
      );
    }
  }
}

#[test]
fn bundle_rejects_mismatched_public_key_and_private_identity() {
  let directory = tempfile::tempdir().unwrap();
  let bundle = directory.path().join("bundle");
  generate_identity(&bundle, None).unwrap();
  let opt = options(&bundle);
  let other = identity::Keypair::generate_ed25519();
  let other_path = directory.path().join("other.key");
  fs::write(&other_path, other.to_protobuf_encoding().unwrap()).unwrap();
  assert!(opt.load_identity(Some(&other_path)).is_err());
  fs::write(bundle.join("node.pub"), other.public().encode_protobuf()).unwrap();
  assert!(opt.load_identity(None).is_err());
}

#[test]
fn bundle_rejects_mismatched_tls_certificate_and_tls_key() {
  let directory = tempfile::tempdir().unwrap();
  let bundle = directory.path().join("bundle");
  generate_identity(&bundle, None).unwrap();
  let opt = options(&bundle);
  let other = identity::Keypair::generate_ed25519();
  let (certificate, private) = tls::certificate::generate(&other).unwrap();
  let original_certificate = fs::read(bundle.join("tls-cert.der")).unwrap();
  fs::write(bundle.join("tls-cert.der"), certificate.as_ref()).unwrap();
  assert!(opt.load_identity(None).is_err());
  fs::write(bundle.join("tls-cert.der"), original_certificate).unwrap();
  fs::write(bundle.join("tls-key.der"), private.secret_der()).unwrap();
  assert!(opt.load_identity(None).is_err());
}

#[test]
fn tls_policy_disables_noise_for_generated_bundle_and_keeps_legacy_defaults() {
  let directory = tempfile::tempdir().unwrap();
  let bundle = directory.path().join("bundle");
  generate_identity(&bundle, None).unwrap();
  let opt = options(&bundle);
  let key = opt.load_identity(None).unwrap();
  assert_eq!(
    SecurityUpgrade::tcp(&key, &opt).unwrap().protocol_info(),
    ["/tls/1.0.0"]
  );
  assert_eq!(
    SecurityUpgrade::websocket(&key, &opt)
      .unwrap()
      .protocol_info(),
    ["/tls/1.0.0"]
  );
  let default = TlsOpt::default();
  assert_eq!(
    SecurityUpgrade::tcp(&key, &default)
      .unwrap()
      .protocol_info(),
    ["/tls/1.0.0", "/noise"]
  );
  assert_eq!(
    SecurityUpgrade::websocket(&key, &default)
      .unwrap()
      .protocol_info(),
    ["/noise"]
  );
  let mut transport = quic_transport(&key, &opt);
  let result = libp2p::Transport::listen_on(
    &mut transport,
    libp2p::core::transport::ListenerId::next(),
    "/ip4/127.0.0.1/udp/0/quic-v1".parse().unwrap(),
  );
  assert!(result.is_err());
}

#[test]
fn rustls_mutual_handshake_uses_generated_certificates_and_hybrid_key_exchange() {
  let directory = tempfile::tempdir().unwrap();
  let server_bundle = directory.path().join("server");
  let client_bundle = directory.path().join("client");
  generate_identity(&server_bundle, None).unwrap();
  generate_identity(&client_bundle, None).unwrap();
  let server_opt = options(&server_bundle);
  let client_opt = options(&client_bundle);
  let server_identity = server_opt.load_identity(None).unwrap();
  let client_identity = client_opt.load_identity(None).unwrap();
  let server_config = config::TlsConfig::new(&server_identity, &server_opt).unwrap();
  let client_config = config::TlsConfig::new(&client_identity, &client_opt).unwrap();
  let mut server = ServerConnection::new(server_config.server).unwrap();
  let mut client = ClientConnection::new(
    client_config.client,
    ServerName::from(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)),
  )
  .unwrap();
  for _round in 0 .. 16 {
    let mut bytes = Vec::new();
    client.write_tls(&mut bytes).unwrap();
    if !bytes.is_empty() {
      server.read_tls(&mut Cursor::new(bytes)).unwrap();
      server.process_new_packets().unwrap();
    }
    let mut bytes = Vec::new();
    server.write_tls(&mut bytes).unwrap();
    if !bytes.is_empty() {
      client.read_tls(&mut Cursor::new(bytes)).unwrap();
      client.process_new_packets().unwrap();
    }
    if !server.is_handshaking() && !client.is_handshaking() {
      break;
    }
  }
  assert!(!server.is_handshaking() && !client.is_handshaking());
  assert_eq!(
    client.negotiated_key_exchange_group().unwrap().name(),
    NamedGroup::X25519MLKEM768
  );
  assert_eq!(
    server.negotiated_key_exchange_group().unwrap().name(),
    NamedGroup::X25519MLKEM768
  );
  assert_eq!(
    client.protocol_version(),
    Some(rustls::ProtocolVersion::TLSv1_3)
  );
  assert_eq!(client.alpn_protocol(), Some(b"libp2p".as_slice()));
  assert_eq!(
    client.peer_certificates().unwrap()[0].as_ref(),
    fs::read(server_bundle.join("tls-cert.der")).unwrap()
  );
  assert_eq!(
    server.peer_certificates().unwrap()[0].as_ref(),
    fs::read(client_bundle.join("tls-cert.der")).unwrap()
  );
  assert_eq!(
    tls::certificate::parse(&client.peer_certificates().unwrap()[0])
      .unwrap()
      .peer_id(),
    PeerId::from(server_identity.public())
  );
}
