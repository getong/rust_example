use std::{
  io,
  net::{IpAddr, Ipv4Addr},
  sync::Arc,
};

use anyhow::{Context, ensure};
use futures::{AsyncRead, AsyncWrite};
use futures_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use libp2p::{PeerId, identity, tls};
use rustls::{
  NamedGroup,
  pki_types::{CertificateDer, PrivateKeyDer, ServerName},
  sign::{CertifiedKey, SingleCertAndKey},
};

use super::TlsOpt;

#[derive(Clone)]
pub(super) struct TlsConfig {
  pub(super) server: Arc<rustls::ServerConfig>,
  pub(super) client: Arc<rustls::ClientConfig>,
  require_post_quantum: bool,
}

impl TlsConfig {
  pub(super) fn new(identity: &identity::Keypair, opt: &TlsOpt) -> anyhow::Result<Self> {
    let mut server = tls::make_server_config(identity)?;
    let mut client = tls::make_client_config(identity, None)?;
    if let Some(bundle) = &opt.tls_identity {
      let public =
        identity::PublicKey::try_decode_protobuf(&std::fs::read(bundle.join("node.pub"))?)?;
      ensure!(
        public == identity.public(),
        "TLS bundle public key does not match the local identity"
      );
      let certificate = CertificateDer::from(
        std::fs::read(bundle.join("tls-cert.der")).context("read TLS certificate")?,
      );
      let parsed =
        tls::certificate::parse(&certificate).context("verify libp2p TLS certificate")?;
      ensure!(
        parsed.peer_id() == PeerId::from(identity.public()),
        "TLS certificate does not match the local identity"
      );
      let private_key = PrivateKeyDer::try_from(
        std::fs::read(bundle.join("tls-key.der")).context("read TLS private key")?,
      )
      .map_err(anyhow::Error::msg)?;
      let signing_key = server
        .crypto_provider()
        .key_provider
        .load_private_key(private_key)?;
      let signer = signing_key
        .choose_scheme(&[rustls::SignatureScheme::ECDSA_NISTP256_SHA256])
        .context("TLS bundle requires an ECDSA P256 signing key")?;
      let message = b"openraft-libp2p-cluster TLS key consistency";
      let signature = signer.sign(message)?;
      parsed
        .verify_signature(signer.scheme(), message, &signature)
        .context("TLS private key does not match certificate")?;
      let certified = CertifiedKey::new(vec![certificate], signing_key);
      let resolver = Arc::new(SingleCertAndKey::from(certified));
      server.cert_resolver = resolver.clone();
      client.client_auth_cert_resolver = resolver;
    }
    ensure!(
      client
        .crypto_provider()
        .kx_groups
        .first()
        .is_some_and(|group| group.name() == NamedGroup::X25519MLKEM768),
      "rustls must prefer X25519MLKEM768"
    );
    Ok(Self {
      server: Arc::new(server),
      client: Arc::new(client),
      require_post_quantum: opt.tls_require_post_quantum,
    })
  }

  pub(super) async fn accept<Socket>(
    &self,
    socket: Socket,
  ) -> io::Result<(PeerId, TlsStream<Socket>)>
  where
    Socket: AsyncRead + AsyncWrite + Unpin,
  {
    let stream = TlsAcceptor::from(self.server.clone())
      .accept(socket)
      .await?;
    self.finish(stream.into())
  }

  pub(super) async fn connect<Socket>(
    &self,
    socket: Socket,
  ) -> io::Result<(PeerId, TlsStream<Socket>)>
  where
    Socket: AsyncRead + AsyncWrite + Unpin,
  {
    let name = ServerName::from(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let stream = TlsConnector::from(self.client.clone())
      .connect(name, socket)
      .await?;
    self.finish(stream.into())
  }

  fn finish<Socket>(&self, stream: TlsStream<Socket>) -> io::Result<(PeerId, TlsStream<Socket>)> {
    let state = stream.get_ref().1;
    if self.require_post_quantum
      && state
        .negotiated_key_exchange_group()
        .is_none_or(|group| group.name() != NamedGroup::X25519MLKEM768)
    {
      return Err(io::Error::other(
        "peer did not negotiate required X25519MLKEM768",
      ));
    }
    let Some([certificate]) = state.peer_certificates() else {
      return Err(io::Error::other(
        "libp2p TLS requires exactly one peer certificate",
      ));
    };
    let peer = tls::certificate::parse(certificate)
      .map_err(io::Error::other)?
      .peer_id();
    Ok((peer, stream))
  }
}
