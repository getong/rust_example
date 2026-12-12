use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use iroh::{
  Endpoint, RelayMode,
  endpoint::{Builder, Connection, presets},
};
use noq_proto::crypto::rustls::HandshakeData;
use rustls::{
  NamedGroup,
  crypto::{CryptoProvider, aws_lc_rs},
};

const ALPN: &[u8] = b"iroh-pq/test/1";
const TIMEOUT: Duration = Duration::from_secs(15);

async fn bind_loopback(builder: Builder) -> Result<Endpoint> {
  builder
    .relay_mode(RelayMode::Disabled)
    .clear_ip_transports()
    .bind_addr("127.0.0.1:0")?
    .alpns(vec![ALPN.to_vec()])
    .bind()
    .await
    .context("bind loopback endpoint")
}

fn assert_hybrid_group(connection: &Connection) -> Result<()> {
  let handshake = connection
    .handshake_data()
    .context("missing handshake data")?
    .downcast::<HandshakeData>()
    .map_err(|_| anyhow::anyhow!("unexpected handshake data type"))?;
  assert_eq!(
    handshake.negotiated_key_exchange_group,
    Some(NamedGroup::X25519MLKEM768)
  );
  Ok(())
}

#[tokio::test]
async fn hybrid_handshake_transfers_data() -> Result<()> {
  let server = bind_loopback(iroh_pq::endpoint_builder(presets::Minimal)).await?;
  let client = bind_loopback(iroh_pq::endpoint_builder(presets::Minimal)).await?;
  let outcome = tokio::time::timeout(TIMEOUT, async {
    let (outgoing, incoming) = tokio::join!(client.connect(server.addr(), ALPN), async {
      server
        .accept()
        .await
        .context("missing incoming connection")?
        .await
        .context("accept")
    });
    let outgoing = outgoing?;
    let incoming = incoming?;
    assert_hybrid_group(&outgoing)?;
    assert_hybrid_group(&incoming)?;
    assert_eq!(outgoing.remote_id(), server.id());
    assert_eq!(incoming.remote_id(), client.id());

    let message = b"post-quantum confidential payload";
    let (mut send, mut recv) = outgoing.open_bi().await?;
    send.write_all(message).await?;
    send.finish()?;
    let (mut reply, mut request) = incoming.accept_bi().await?;
    let received = request.read_to_end(1024).await?;
    assert_eq!(received, message);
    reply.write_all(&received).await?;
    reply.finish()?;
    assert_eq!(recv.read_to_end(1024).await?, message);
    Ok::<_, anyhow::Error>(())
  })
  .await;
  client.close().await;
  server.close().await;
  outcome??;
  Ok(())
}

async fn reject_classical_peer(classical_server: bool) -> Result<()> {
  let classical_provider = CryptoProvider {
    kx_groups: vec![aws_lc_rs::kx_group::X25519],
    ..aws_lc_rs::default_provider()
  };
  let classical = Endpoint::builder(presets::Minimal).crypto_provider(Arc::new(classical_provider));
  let hybrid = iroh_pq::endpoint_builder(presets::Minimal);
  let (server_builder, client_builder) = if classical_server {
    (classical, hybrid)
  } else {
    (hybrid, classical)
  };
  let server = bind_loopback(server_builder).await?;
  let client = bind_loopback(client_builder).await?;
  let outcome = tokio::time::timeout(TIMEOUT, async {
    let (outgoing, incoming) = tokio::join!(client.connect(server.addr(), ALPN), async {
      server
        .accept()
        .await
        .context("missing incoming connection")?
        .await
        .context("accept")
    });
    ensure!(
      outgoing.is_err(),
      "client accepted a classical-only handshake"
    );
    ensure!(
      incoming.is_err(),
      "server accepted a classical-only handshake"
    );
    Ok::<_, anyhow::Error>(())
  })
  .await;
  client.close().await;
  server.close().await;
  outcome??;
  Ok(())
}

#[tokio::test]
async fn rejects_classical_only_client() -> Result<()> {
  reject_classical_peer(false).await
}

#[tokio::test]
async fn rejects_classical_only_server() -> Result<()> {
  reject_classical_peer(true).await
}
