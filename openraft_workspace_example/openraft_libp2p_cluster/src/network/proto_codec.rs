//! Wire codec for `/openraft/rpc/4` with `/openraft/rpc/3` and `/openraft/rpc/2` fallback.
//!
//! Every RPC kind travels in one envelope tagged with a `kind` field:
//!   - raft ops encode as sonic-rs JSON, with full-snapshot data carried out-of-band in the
//!     envelope's binary frame (raw in /4 and /3, zstd in /2, so snapshot bytes never pass through
//!     the JSON encoder);
//!   - kv ops keep their protobuf (prost) encoding;
//!   - sqlite-sync and task ops (tarpc envelopes) encode as JSON.

use std::io::{self, Read};

use bytes::Bytes;
use futures::prelude::*;
use libp2p::StreamProtocol;
use prost::Message;
use serde::{Serialize, de::DeserializeOwned};

use crate::{
  background::{self, WorkClass},
  network::{
    bulk_transfer,
    rpc::{RaftRpcOp, RaftRpcRequest, UnifiedRpcRequest, UnifiedRpcResponse},
  },
};

/// Requests carry raft full snapshots (out-of-band binary frame), so the
/// request limit is far above a typical RPC.
const REQUEST_MAX: u64 = 64 * 1024 * 1024;
const RESPONSE_MAX: u64 = 10 * 1024 * 1024;

/// zstd level for the snapshot frame: 3 is the ratio/speed sweet spot for
/// bulk state-machine data.
const SNAPSHOT_ZSTD_LEVEL: i32 = 3;

/// `kind` tag values on the wire. 0 is reserved (absent field in old
/// envelopes); never reuse a value for a different payload encoding.
const KIND_RAFT: u32 = 1;
const KIND_KV: u32 = 2;
const KIND_SQLITE_SYNC: u32 = 3;
const KIND_TASK: u32 = 4;
const KIND_WASM_SYNC: u32 = 5;

#[derive(Clone)]
pub struct UnifiedCodec {
  request_size_maximum: u64,
  response_size_maximum: u64,
  snapshot_size_maximum: u64,
}

impl Default for UnifiedCodec {
  fn default() -> Self {
    Self {
      request_size_maximum: REQUEST_MAX,
      response_size_maximum: RESPONSE_MAX,
      snapshot_size_maximum: bulk_transfer::SNAPSHOT_MAX,
    }
  }
}

impl UnifiedCodec {
  pub fn protocols() -> [(StreamProtocol, libp2p::request_response::ProtocolSupport); 3] {
    [
      bulk_transfer::PROTOCOL,
      bulk_transfer::LEGACY_PROTOCOL,
      "/openraft/rpc/2",
    ]
    .map(|protocol| {
      (
        StreamProtocol::new(protocol),
        libp2p::request_response::ProtocolSupport::Full,
      )
    })
  }

  pub fn set_request_size_maximum(mut self, request_size_maximum: u64) -> Self {
    self.request_size_maximum = request_size_maximum;
    self
  }

  pub fn set_response_size_maximum(mut self, response_size_maximum: u64) -> Self {
    self.response_size_maximum = response_size_maximum;
    self
  }

  pub fn set_snapshot_size_maximum(mut self, snapshot_size_maximum: u64) -> Self {
    self.snapshot_size_maximum = snapshot_size_maximum;
    self
  }
}

/// Wire framing: decoded from a `Bytes` buffer, so `payload` and `binary`
/// are zero-copy refcounted slices of the read buffer.
#[derive(Clone, PartialEq, Message)]
struct ProtoEnvelope {
  /// Kind-specific encoding of the RPC value (JSON or protobuf).
  #[prost(bytes = "bytes", tag = "1")]
  payload: Bytes,
  /// Out-of-band binary frame; raw in /4 and /3, zstd in /2.
  #[prost(bytes = "bytes", tag = "2")]
  binary: Bytes,
  /// Which `UnifiedRpc*` variant the payload decodes into.
  #[prost(uint32, tag = "3")]
  kind: u32,
}

impl libp2p::request_response::Codec for UnifiedCodec {
  type Protocol = StreamProtocol;
  type Request = UnifiedRpcRequest;
  type Response = UnifiedRpcResponse;

  fn read_request<T>(
    &mut self,
    protocol: &Self::Protocol,
    io: &mut T,
  ) -> impl Future<Output = io::Result<Self::Request>> + Send
  where
    T: AsyncRead + Unpin + Send,
  {
    let limit = self.request_size_maximum;
    let snapshot_limit = self.snapshot_size_maximum;
    let bulk = bulk_transfer::supports(protocol.as_ref());
    let checksum = protocol.as_ref() == bulk_transfer::PROTOCOL;
    async move {
      let envelope = if bulk {
        let data = bulk_transfer::read(io, snapshot_limit.max(limit), checksum).await?;
        ProtoEnvelope::decode(Bytes::from(data)).map_err(invalid_data)?
      } else {
        read_envelope(io, limit).await?
      };
      if envelope.payload.len() as u64 > limit {
        return Err(invalid_data("rpc payload exceeds size limit"));
      }
      let class = envelope_work_class(&envelope);
      background::run(class, move || {
        decode_unified_request(envelope, bulk, snapshot_limit)
      })
      .await?
    }
  }

  fn read_response<T>(
    &mut self,
    protocol: &Self::Protocol,
    io: &mut T,
  ) -> impl Future<Output = io::Result<Self::Response>> + Send
  where
    T: AsyncRead + Unpin + Send,
  {
    let limit = self.response_size_maximum;
    let bulk = bulk_transfer::supports(protocol.as_ref());
    let checksum = protocol.as_ref() == bulk_transfer::PROTOCOL;
    async move {
      let envelope = if bulk {
        let data = bulk_transfer::read(io, limit, checksum).await?;
        ProtoEnvelope::decode(Bytes::from(data)).map_err(invalid_data)?
      } else {
        read_envelope(io, limit).await?
      };
      let class = envelope_work_class(&envelope);
      background::run(class, move || {
        decode_unified_response(envelope, bulk, limit)
      })
      .await?
    }
  }

  fn write_request<T>(
    &mut self,
    protocol: &Self::Protocol,
    io: &mut T,
    req: Self::Request,
  ) -> impl Future<Output = io::Result<()>> + Send
  where
    T: AsyncWrite + Unpin + Send,
  {
    let bulk = bulk_transfer::supports(protocol.as_ref());
    let checksum = protocol.as_ref() == bulk_transfer::PROTOCOL;
    let class = if req.is_bulk() {
      WorkClass::Bulk
    } else {
      WorkClass::Foreground
    };
    let limit = if bulk
      && matches!(
        &req,
        UnifiedRpcRequest::Raft(RaftRpcRequest {
          op: RaftRpcOp::FullSnapshot { .. },
          ..
        })
      ) {
      self.snapshot_size_maximum
    } else {
      self.request_size_maximum
    };
    async move {
      let data = background::run(class, move || encode_unified_request(req, bulk)).await??;
      if bulk {
        bulk_transfer::write(io, data, limit, checksum).await
      } else {
        write_encoded(io, data, limit).await
      }
    }
  }

  fn write_response<T>(
    &mut self,
    protocol: &Self::Protocol,
    io: &mut T,
    resp: Self::Response,
  ) -> impl Future<Output = io::Result<()>> + Send
  where
    T: AsyncWrite + Unpin + Send,
  {
    let bulk = bulk_transfer::supports(protocol.as_ref());
    let checksum = protocol.as_ref() == bulk_transfer::PROTOCOL;
    let limit = self.response_size_maximum;
    let class = if resp.is_bulk() {
      WorkClass::Bulk
    } else {
      WorkClass::Foreground
    };
    async move {
      let data = background::run(class, move || encode_unified_response(resp, bulk)).await??;
      if bulk {
        bulk_transfer::write(io, data, limit, checksum).await
      } else {
        write_encoded(io, data, limit).await
      }
    }
  }
}

fn envelope_work_class(envelope: &ProtoEnvelope) -> WorkClass {
  if !envelope.binary.is_empty() || envelope.payload.len() >= 64 * 1024 {
    WorkClass::Bulk
  } else {
    WorkClass::Foreground
  }
}

fn encode_unified_request(req: UnifiedRpcRequest, bulk: bool) -> io::Result<Vec<u8>> {
  let envelope = match req {
    UnifiedRpcRequest::Raft(mut raft) => {
      // Full-snapshot data bypasses the JSON payload: pulled out of the op,
      // zstd-compressed, and carried in the envelope's binary frame.
      let snapshot_data = match &mut raft.op {
        RaftRpcOp::FullSnapshot { data, .. } => std::mem::take(data),
        _ => Vec::new(),
      };
      let binary = encode_binary(snapshot_data, bulk)?;
      ProtoEnvelope {
        payload: encode_json(&raft)?.into(),
        binary,
        kind: KIND_RAFT,
      }
    }
    UnifiedRpcRequest::Kv(kv) => ProtoEnvelope {
      payload: kv.encode_to_vec().into(),
      binary: Bytes::new(),
      kind: KIND_KV,
    },
    UnifiedRpcRequest::SqliteSync(msg) => ProtoEnvelope {
      payload: encode_json(&msg)?.into(),
      binary: Bytes::new(),
      kind: KIND_SQLITE_SYNC,
    },
    UnifiedRpcRequest::Task(msg) => ProtoEnvelope {
      payload: encode_json(&msg)?.into(),
      binary: Bytes::new(),
      kind: KIND_TASK,
    },
    UnifiedRpcRequest::WasmSync(msg) => ProtoEnvelope {
      payload: encode_json(&msg)?.into(),
      binary: Bytes::new(),
      kind: KIND_WASM_SYNC,
    },
  };
  Ok(envelope.encode_to_vec())
}

fn decode_unified_request(
  envelope: ProtoEnvelope,
  bulk: bool,
  snapshot_limit: u64,
) -> io::Result<UnifiedRpcRequest> {
  if envelope.kind != KIND_RAFT && !envelope.binary.is_empty() {
    return Err(invalid_data("binary frame on a non-raft request"));
  }
  match envelope.kind {
    KIND_RAFT => {
      let mut request: RaftRpcRequest = decode_json(&envelope.payload)?;
      attach_snapshot_binary(&mut request, &envelope.binary, bulk, snapshot_limit)?;
      if matches!(&request.op, RaftRpcOp::FullSnapshot { data, .. } if data.len() as u64 > snapshot_limit)
      {
        return Err(invalid_data("snapshot exceeds size limit"));
      }
      Ok(UnifiedRpcRequest::Raft(request))
    }
    KIND_KV => Ok(UnifiedRpcRequest::Kv(
      Message::decode(envelope.payload).map_err(invalid_data)?,
    )),
    KIND_SQLITE_SYNC => Ok(UnifiedRpcRequest::SqliteSync(decode_json(
      &envelope.payload,
    )?)),
    KIND_TASK => Ok(UnifiedRpcRequest::Task(decode_json(&envelope.payload)?)),
    KIND_WASM_SYNC => Ok(UnifiedRpcRequest::WasmSync(decode_json(&envelope.payload)?)),
    other => Err(invalid_data(format!("unknown rpc request kind: {other}"))),
  }
}

fn encode_unified_response(resp: UnifiedRpcResponse, bulk: bool) -> io::Result<Vec<u8>> {
  let envelope = match resp {
    UnifiedRpcResponse::Raft(raft) => ProtoEnvelope {
      payload: encode_json(&raft)?.into(),
      binary: Bytes::new(),
      kind: KIND_RAFT,
    },
    UnifiedRpcResponse::Kv(kv) => ProtoEnvelope {
      payload: kv.encode_to_vec().into(),
      binary: Bytes::new(),
      kind: KIND_KV,
    },
    UnifiedRpcResponse::SqliteSync(msg) => ProtoEnvelope {
      payload: encode_json(&msg)?.into(),
      binary: Bytes::new(),
      kind: KIND_SQLITE_SYNC,
    },
    UnifiedRpcResponse::Task(msg) => ProtoEnvelope {
      payload: encode_json(&msg)?.into(),
      binary: Bytes::new(),
      kind: KIND_TASK,
    },
    UnifiedRpcResponse::WasmSync(mut msg) => {
      // Wasm chunk bytes bypass the JSON payload the same way raft
      // snapshot data does: pulled out of the response, zstd-compressed,
      // carried in the envelope's binary frame.
      let chunk_data = match &mut msg {
        crate::wasm_sync::WasmSyncResponse::Chunk { data, .. } => std::mem::take(data),
        _ => Vec::new(),
      };
      let binary = encode_binary(chunk_data, bulk)?;
      ProtoEnvelope {
        payload: encode_json(&msg)?.into(),
        binary,
        kind: KIND_WASM_SYNC,
      }
    }
  };
  Ok(envelope.encode_to_vec())
}

fn decode_unified_response(
  envelope: ProtoEnvelope,
  bulk: bool,
  limit: u64,
) -> io::Result<UnifiedRpcResponse> {
  if envelope.kind != KIND_WASM_SYNC && !envelope.binary.is_empty() {
    return Err(invalid_data("binary frame on a non-wasm response"));
  }
  match envelope.kind {
    KIND_RAFT => Ok(UnifiedRpcResponse::Raft(decode_json(&envelope.payload)?)),
    KIND_KV => Ok(UnifiedRpcResponse::Kv(
      Message::decode(envelope.payload).map_err(invalid_data)?,
    )),
    KIND_SQLITE_SYNC => Ok(UnifiedRpcResponse::SqliteSync(decode_json(
      &envelope.payload,
    )?)),
    KIND_TASK => Ok(UnifiedRpcResponse::Task(decode_json(&envelope.payload)?)),
    KIND_WASM_SYNC => {
      let mut response: crate::wasm_sync::WasmSyncResponse = decode_json(&envelope.payload)?;
      if !envelope.binary.is_empty() {
        let crate::wasm_sync::WasmSyncResponse::Chunk { data, .. } = &mut response else {
          return Err(invalid_data(
            "binary frame on a non-chunk wasm sync response",
          ));
        };
        *data = decode_binary(&envelope.binary, bulk, limit)?;
      }
      Ok(UnifiedRpcResponse::WasmSync(response))
    }
    other => Err(invalid_data(format!("unknown rpc response kind: {other}"))),
  }
}

/// Reattach an out-of-band snapshot frame to the decoded raft request.
fn attach_snapshot_binary(
  request: &mut RaftRpcRequest,
  binary: &[u8],
  bulk: bool,
  limit: u64,
) -> io::Result<()> {
  if binary.is_empty() {
    return Ok(());
  }
  let RaftRpcOp::FullSnapshot { data, .. } = &mut request.op else {
    return Err(invalid_data("binary frame on a non-snapshot raft request"));
  };
  if !data.is_empty() {
    return Err(invalid_data("duplicate snapshot data"));
  }
  *data = decode_binary(binary, bulk, limit)?;
  Ok(())
}

fn encode_binary(data: Vec<u8>, bulk: bool) -> io::Result<Bytes> {
  if bulk || data.is_empty() {
    Ok(data.into())
  } else {
    zstd::stream::encode_all(data.as_slice(), SNAPSHOT_ZSTD_LEVEL)
      .map(Bytes::from)
      .map_err(invalid_data)
  }
}

fn decode_binary(binary: &[u8], bulk: bool, limit: u64) -> io::Result<Vec<u8>> {
  if bulk {
    if binary.len() as u64 > limit {
      return Err(invalid_data("binary frame exceeds size limit"));
    }
    return Ok(binary.to_vec());
  }
  let decoder = zstd::stream::read::Decoder::new(binary).map_err(invalid_data)?;
  let mut data = Vec::new();
  Read::take(decoder, limit.saturating_add(1))
    .read_to_end(&mut data)
    .map_err(invalid_data)?;
  if data.len() as u64 > limit {
    return Err(invalid_data("decoded binary frame exceeds size limit"));
  }
  Ok(data)
}

async fn read_envelope<T>(io: &mut T, limit: u64) -> io::Result<ProtoEnvelope>
where
  T: AsyncRead + Unpin + Send,
{
  let mut buf = Vec::new();
  io.take(limit.saturating_add(1))
    .read_to_end(&mut buf)
    .await?;
  if buf.len() as u64 > limit {
    return Err(invalid_data("rpc envelope exceeds size limit"));
  }
  ProtoEnvelope::decode(Bytes::from(buf)).map_err(invalid_data)
}

async fn write_encoded<T>(io: &mut T, data: Vec<u8>, limit: u64) -> io::Result<()>
where
  T: AsyncWrite + Unpin + Send,
{
  if data.len() as u64 > limit {
    return Err(invalid_data("rpc envelope exceeds size limit"));
  }
  io.write_all(data.as_ref()).await?;
  Ok(())
}

fn encode_json<T: Serialize>(value: &T) -> io::Result<Vec<u8>> {
  sonic_rs::to_vec(value).map_err(invalid_data)
}

fn decode_json<T: DeserializeOwned>(bytes: &[u8]) -> io::Result<T> {
  sonic_rs::from_slice(bytes).map_err(invalid_data)
}

fn invalid_data<E>(err: E) -> io::Error
where
  E: Into<Box<dyn std::error::Error + Send + Sync>>,
{
  io::Error::new(io::ErrorKind::InvalidData, err)
}

#[cfg(test)]
mod tests {
  use futures::io::Cursor;
  use libp2p::request_response::Codec;

  use super::*;
  use crate::{
    NodeId,
    network::rpc::RaftRpcResponse,
    proto::raft_kv::{GetValueRequest, RaftKvRequest, raft_kv_request::Op as KvRequestOp},
    typ::{SnapshotMeta, Vote},
  };

  fn protocol() -> StreamProtocol {
    StreamProtocol::new("/test/rpc/2")
  }

  async fn roundtrip_request(req: UnifiedRpcRequest) -> (usize, UnifiedRpcRequest) {
    roundtrip_request_on(req, protocol()).await
  }

  async fn roundtrip_request_on(
    req: UnifiedRpcRequest,
    protocol: StreamProtocol,
  ) -> (usize, UnifiedRpcRequest) {
    let mut codec = UnifiedCodec::default();
    let mut buf = Cursor::new(Vec::new());
    codec
      .write_request(&protocol, &mut buf, req)
      .await
      .expect("write rpc request");
    let encoded = buf.into_inner();
    let encoded_len = encoded.len();
    let mut read = Cursor::new(encoded);
    let decoded = codec
      .read_request(&protocol, &mut read)
      .await
      .expect("read rpc request");
    (encoded_len, decoded)
  }

  #[tokio::test]
  async fn bulk_snapshot_exceeds_legacy_frame_limit() {
    let data = vec![b'x'; REQUEST_MAX as usize + 1024];
    let (wire_len, request) = roundtrip_request_on(
      UnifiedRpcRequest::Raft(RaftRpcRequest {
        group_id: "new-learner".into(),
        op: RaftRpcOp::FullSnapshot {
          vote: Vote::new(1, NodeId::from("leader")),
          meta: SnapshotMeta::default(),
          data: data.clone(),
        },
      }),
      StreamProtocol::new(bulk_transfer::PROTOCOL),
    )
    .await;
    assert!(wire_len < data.len() / 100);
    let UnifiedRpcRequest::Raft(RaftRpcRequest {
      op: RaftRpcOp::FullSnapshot { data: restored, .. },
      ..
    }) = request
    else {
      panic!("expected snapshot")
    };
    assert_eq!(restored, data);
  }

  #[tokio::test]
  async fn bulk_migration_rpc_compresses_the_whole_batch() {
    let entries: Vec<_> = (0 .. 300)
      .map(|index| crate::types_kv::KvPair {
        key: format!("key-{index:04}"),
        value: "repeated migration value".repeat(100),
      })
      .collect();
    let raw_size = sonic_rs::to_vec(&entries).unwrap().len();
    let payload = sonic_rs::to_string(&sonic_rs::json!({
      "id": "migration-1", "attempt": 7, "batch_seq": 2, "entries": entries,
    }))
    .unwrap();
    let (wire_len, decoded) = roundtrip_request_on(
      UnifiedRpcRequest::Kv(RaftKvRequest {
        group_id: "users".into(),
        local_physical: true,
        op: Some(KvRequestOp::ShardAdmin(
          crate::proto::raft_kv::ShardAdminRequest {
            method: "import_migration_batch".into(),
            payload: payload.clone(),
          },
        )),
      }),
      StreamProtocol::new(bulk_transfer::PROTOCOL),
    )
    .await;
    assert!(wire_len < raw_size / 10);
    let UnifiedRpcRequest::Kv(RaftKvRequest {
      op: Some(KvRequestOp::ShardAdmin(restored)),
      ..
    }) = decoded
    else {
      panic!("expected batch write")
    };
    assert_eq!(restored.method, "import_migration_batch");
    assert_eq!(restored.payload, payload);
  }

  #[tokio::test]
  async fn bulk_wasm_response_uses_single_compression_layer() {
    let data = vec![42; 2 * 1024 * 1024];
    let mut codec = UnifiedCodec::default();
    let protocol = StreamProtocol::new(bulk_transfer::PROTOCOL);
    let mut stream = Cursor::new(Vec::new());
    codec
      .write_response(
        &protocol,
        &mut stream,
        UnifiedRpcResponse::WasmSync(crate::wasm_sync::WasmSyncResponse::Chunk {
          sha256: "a".repeat(64),
          index: 2,
          data: data.clone(),
        }),
      )
      .await
      .unwrap();
    assert!(stream.get_ref().len() < data.len() / 10);
    stream.set_position(0);
    let UnifiedRpcResponse::WasmSync(crate::wasm_sync::WasmSyncResponse::Chunk {
      data: restored,
      ..
    }) = codec.read_response(&protocol, &mut stream).await.unwrap()
    else {
      panic!("expected wasm chunk")
    };
    assert_eq!(restored, data);
  }

  #[tokio::test]
  async fn limits_apply_to_bulk_payloads_and_legacy_decompression() {
    let data = vec![0; 4096];
    let compressed = encode_binary(data.clone(), false).unwrap();
    assert!(decode_binary(&compressed, false, 4095).is_err());
    assert_eq!(decode_binary(&compressed, false, 4096).unwrap(), data);

    let request = UnifiedRpcRequest::Raft(RaftRpcRequest {
      group_id: "oversized".repeat(100),
      op: RaftRpcOp::GetMetrics,
    });
    let mut sender = UnifiedCodec::default();
    let mut receiver = UnifiedCodec::default().set_request_size_maximum(100);
    let protocol = StreamProtocol::new(bulk_transfer::PROTOCOL);
    let mut stream = Cursor::new(Vec::new());
    sender
      .write_request(&protocol, &mut stream, request)
      .await
      .unwrap();
    stream.set_position(0);
    assert!(receiver.read_request(&protocol, &mut stream).await.is_err());
  }

  #[tokio::test]
  async fn checksum_failure_rejects_requests_and_responses() {
    let mut codec = UnifiedCodec::default();
    let protocol = StreamProtocol::new(bulk_transfer::PROTOCOL);
    let mut stream = Cursor::new(Vec::new());
    codec
      .write_request(
        &protocol,
        &mut stream,
        UnifiedRpcRequest::Raft(RaftRpcRequest {
          group_id: "users".into(),
          op: RaftRpcOp::FullSnapshot {
            vote: Vote::new(1, NodeId::from("leader")),
            meta: SnapshotMeta::default(),
            data: vec![42; 2 * 1024 * 1024],
          },
        }),
      )
      .await
      .unwrap();
    *stream.get_mut().last_mut().unwrap() ^= 1;
    stream.set_position(0);
    let error = codec
      .read_request(&protocol, &mut stream)
      .await
      .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("SHA-256 checksum mismatch"));

    let mut stream = Cursor::new(Vec::new());
    codec
      .write_response(
        &protocol,
        &mut stream,
        UnifiedRpcResponse::WasmSync(crate::wasm_sync::WasmSyncResponse::Chunk {
          sha256: "a".repeat(64),
          index: 2,
          data: vec![42; 2 * 1024 * 1024],
        }),
      )
      .await
      .unwrap();
    *stream.get_mut().last_mut().unwrap() ^= 1;
    stream.set_position(0);
    let error = codec
      .read_response(&protocol, &mut stream)
      .await
      .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("SHA-256 checksum mismatch"));
  }

  #[test]
  fn protocol_preference_keeps_legacy_fallback() {
    let protocols = UnifiedCodec::protocols();
    assert_eq!(protocols[0].0.as_ref(), bulk_transfer::PROTOCOL);
    assert_eq!(protocols[1].0.as_ref(), bulk_transfer::LEGACY_PROTOCOL);
    assert_eq!(protocols[2].0.as_ref(), "/openraft/rpc/2");
  }

  #[tokio::test]
  async fn negotiates_bulk_and_legacy_peers_over_libp2p() {
    use libp2p::{
      Swarm, Transport,
      core::{transport::MemoryTransport, upgrade::Version},
      identity, noise, request_response,
      swarm::SwarmEvent,
      yamux,
    };

    fn swarm(
      protocols: Vec<(StreamProtocol, request_response::ProtocolSupport)>,
    ) -> Swarm<request_response::Behaviour<UnifiedCodec>> {
      let key = identity::Keypair::generate_ed25519();
      let transport = MemoryTransport::default()
        .upgrade(Version::V1)
        .authenticate(noise::Config::new(&key).unwrap())
        .multiplex(yamux::Config::default())
        .boxed();
      Swarm::new(
        transport,
        request_response::Behaviour::with_codec(
          UnifiedCodec::default(),
          protocols,
          request_response::Config::default(),
        ),
        key.public().to_peer_id(),
        libp2p::swarm::Config::with_tokio_executor(),
      )
    }

    for protocol in [
      bulk_transfer::PROTOCOL,
      bulk_transfer::LEGACY_PROTOCOL,
      "/openraft/rpc/2",
    ] {
      tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let protocols = vec![(StreamProtocol::new(protocol), request_response::ProtocolSupport::Full)];
        let mut server = swarm(protocols);
        let mut client = swarm(UnifiedCodec::protocols().to_vec());
        server.listen_on("/memory/0".parse().unwrap()).unwrap();
        let address = loop {
          if let SwarmEvent::NewListenAddr { address, .. } = server.select_next_some().await {
            break address;
          }
        };
        let server_id = *server.local_peer_id();
        client.add_peer_address(server_id, address);
        let request_id = client.behaviour_mut().send_request(&server_id, UnifiedRpcRequest::Raft(RaftRpcRequest {
          group_id: "users".into(),
          op: RaftRpcOp::FullSnapshot {
            vote: Vote::new(1, NodeId::from("leader")),
            meta: SnapshotMeta::default(),
            data: vec![42; 2 * 1024 * 1024],
          },
        }));
        loop {
          tokio::select! {
            event = server.select_next_some() => match event {
              SwarmEvent::Behaviour(request_response::Event::Message {
                message: request_response::Message::Request { request, channel, .. }, ..
              }) => {
                let UnifiedRpcRequest::Raft(RaftRpcRequest {
                  op: RaftRpcOp::FullSnapshot { data, .. }, ..
                }) = request else { panic!("expected snapshot") };
                assert_eq!(data, vec![42; 2 * 1024 * 1024]);
                server.behaviour_mut().send_response(channel, UnifiedRpcResponse::Raft(RaftRpcResponse::Error("received".into()))).unwrap();
              }
              SwarmEvent::Behaviour(request_response::Event::InboundFailure { error, .. }) => panic!("inbound RPC failed: {error}"),
              _ => {}
            },
            event = client.select_next_some() => match event {
              SwarmEvent::Behaviour(request_response::Event::Message {
                message: request_response::Message::Response { request_id: observed, response }, ..
              }) => {
                assert_eq!(observed, request_id);
                assert!(matches!(response, UnifiedRpcResponse::Raft(RaftRpcResponse::Error(message)) if message == "received"));
                break;
              }
              SwarmEvent::Behaviour(request_response::Event::OutboundFailure { error, .. }) => panic!("outbound RPC failed: {error}"),
              _ => {}
            },
          }
        }
      }).await.expect("RPC negotiation timed out");
    }
  }

  #[tokio::test]
  async fn full_snapshot_roundtrips_out_of_band() {
    let data = b"openraft-snapshot-payload-".repeat(50_000);
    let req = UnifiedRpcRequest::Raft(RaftRpcRequest {
      group_id: "users".to_string(),
      op: RaftRpcOp::FullSnapshot {
        vote: Vote::new(1, NodeId::from("node-a")),
        meta: SnapshotMeta::default(),
        data: data.clone(),
      },
    });

    let (encoded_len, decoded) = roundtrip_request(req).await;
    // The snapshot bytes travel zstd-compressed outside the JSON payload, so
    // the wire size must be well under the raw snapshot size (a JSON number
    // array would be ~4x larger instead).
    assert!(
      encoded_len < data.len() / 2,
      "expected compressed out-of-band frame: encoded={encoded_len}, raw={}",
      data.len()
    );

    let UnifiedRpcRequest::Raft(decoded) = decoded else {
      panic!("expected raft request");
    };
    assert_eq!(decoded.group_id, "users");
    match decoded.op {
      RaftRpcOp::FullSnapshot {
        data: decoded_data, ..
      } => assert_eq!(decoded_data, data),
      other => panic!("expected FullSnapshot, got {other:?}"),
    }
  }

  #[tokio::test]
  async fn empty_snapshot_roundtrips() {
    let req = UnifiedRpcRequest::Raft(RaftRpcRequest {
      group_id: "orders".to_string(),
      op: RaftRpcOp::FullSnapshot {
        vote: Vote::new(2, NodeId::from("node-b")),
        meta: SnapshotMeta::default(),
        data: Vec::new(),
      },
    });

    let (_, decoded) = roundtrip_request(req).await;
    match decoded {
      UnifiedRpcRequest::Raft(RaftRpcRequest {
        op: RaftRpcOp::FullSnapshot { data, .. },
        ..
      }) => assert!(data.is_empty()),
      other => panic!("expected FullSnapshot, got {other:?}"),
    }
  }

  #[tokio::test]
  async fn raft_metrics_request_roundtrips() {
    let req = UnifiedRpcRequest::Raft(RaftRpcRequest {
      group_id: "products".to_string(),
      op: RaftRpcOp::GetMetrics,
    });

    let (_, decoded) = roundtrip_request(req).await;
    match decoded {
      UnifiedRpcRequest::Raft(request) => {
        assert_eq!(request.group_id, "products");
        assert!(matches!(request.op, RaftRpcOp::GetMetrics));
      }
      other => panic!("expected Raft, got {other:?}"),
    }
  }

  #[tokio::test]
  async fn kv_request_roundtrips_as_protobuf() {
    let req = UnifiedRpcRequest::Kv(RaftKvRequest {
      group_id: "users".to_string(),
      local_physical: false,
      op: Some(KvRequestOp::Get(GetValueRequest {
        key: "alpha".to_string(),
      })),
    });

    let (_, decoded) = roundtrip_request(req).await;
    match decoded {
      UnifiedRpcRequest::Kv(request) => {
        assert_eq!(request.group_id, "users");
        match request.op {
          Some(KvRequestOp::Get(get)) => assert_eq!(get.key, "alpha"),
          other => panic!("expected Get, got {other:?}"),
        }
      }
      other => panic!("expected Kv, got {other:?}"),
    }
  }

  #[tokio::test]
  async fn wasm_sync_chunk_roundtrips_out_of_band() {
    let mut codec = UnifiedCodec::default();
    let data = b"wasm-module-chunk-".repeat(10_000);
    let resp = UnifiedRpcResponse::WasmSync(crate::wasm_sync::WasmSyncResponse::Chunk {
      sha256: "a".repeat(64),
      index: 3,
      data: data.clone(),
    });
    let mut buf = Cursor::new(Vec::new());
    codec
      .write_response(&protocol(), &mut buf, resp)
      .await
      .expect("write wasm sync response");
    let encoded = buf.into_inner();
    // Chunk bytes must travel compressed outside the JSON payload, not as a
    // JSON number array.
    assert!(encoded.len() < data.len() / 2);
    let mut read = Cursor::new(encoded);
    let decoded = codec
      .read_response(&protocol(), &mut read)
      .await
      .expect("read wasm sync response");
    match decoded {
      UnifiedRpcResponse::WasmSync(crate::wasm_sync::WasmSyncResponse::Chunk {
        sha256,
        index,
        data: decoded_data,
      }) => {
        assert_eq!(sha256, "a".repeat(64));
        assert_eq!(index, 3);
        assert_eq!(decoded_data, data);
      }
      other => panic!("expected wasm sync chunk, got {other:?}"),
    }

    // Requests and non-chunk responses stay pure JSON.
    let req = UnifiedRpcRequest::WasmSync(crate::wasm_sync::WasmSyncRequest::Chunk {
      sha256: "b".repeat(64),
      index: 0,
    });
    let (_, decoded) = roundtrip_request(req).await;
    match decoded {
      UnifiedRpcRequest::WasmSync(crate::wasm_sync::WasmSyncRequest::Chunk { sha256, index }) => {
        assert_eq!(sha256, "b".repeat(64));
        assert_eq!(index, 0);
      }
      other => panic!("expected wasm sync chunk request, got {other:?}"),
    }
  }

  #[tokio::test]
  async fn response_roundtrips() {
    let mut codec = UnifiedCodec::default();
    let resp = UnifiedRpcResponse::Raft(RaftRpcResponse::Error("boom".to_string()));
    let mut buf = Cursor::new(Vec::new());
    codec
      .write_response(&protocol(), &mut buf, resp)
      .await
      .expect("write rpc response");
    let mut read = Cursor::new(buf.into_inner());
    let decoded = codec
      .read_response(&protocol(), &mut read)
      .await
      .expect("read rpc response");
    match decoded {
      UnifiedRpcResponse::Raft(RaftRpcResponse::Error(message)) => assert_eq!(message, "boom"),
      other => panic!("expected raft Error, got {other:?}"),
    }
  }
}
