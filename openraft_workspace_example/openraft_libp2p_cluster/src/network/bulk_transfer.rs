use std::io::{self, Read, Write};

use futures::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use sha2::{Digest, Sha256};

pub(crate) const PROTOCOL: &str = "/openraft/rpc/4";
pub(crate) const LEGACY_PROTOCOL: &str = "/openraft/rpc/3";
pub(crate) const SNAPSHOT_MAX: u64 = 2 * 1024 * 1024 * 1024;
const CHUNK_MAX: usize = 1024 * 1024;
const COMPRESS_MIN: usize = 1024;
const RAW: u8 = 0;
const BROTLI: u8 = 1;
const SHA256_LEN: usize = 32;

pub(crate) fn supports(protocol: &str) -> bool {
  matches!(protocol, PROTOCOL | LEGACY_PROTOCOL)
}

fn invalid(message: &str) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidData, message)
}

fn encode_chunk(raw: Vec<u8>) -> io::Result<(u8, Vec<u8>)> {
  if raw.len() >= COMPRESS_MIN {
    let mut compressor = brotli::CompressorWriter::new(Vec::new(), 4096, 3, 20);
    compressor.write_all(&raw)?;
    let compressed = compressor.finish()?;
    if compressed.len() < raw.len() {
      return Ok((BROTLI, compressed));
    }
  }
  Ok((RAW, raw))
}

fn decode_chunk(encoding: u8, encoded: Vec<u8>, raw_len: usize) -> io::Result<Vec<u8>> {
  match encoding {
    RAW if encoded.len() == raw_len => Ok(encoded),
    BROTLI if encoded.len() < raw_len => {
      let mut decoded = Vec::new();
      let mut decompressor = brotli::Decompressor::new(encoded.as_slice(), 4096);
      Read::by_ref(&mut decompressor)
        .take(raw_len as u64 + 1)
        .read_to_end(&mut decoded)?;
      if decoded.len() != raw_len {
        return Err(invalid("bulk chunk decoded size mismatch"));
      }
      Ok(decoded)
    }
    _ => Err(invalid("invalid bulk chunk encoding or size")),
  }
}

pub(crate) async fn write<T>(
  stream: &mut T,
  data: Vec<u8>,
  limit: u64,
  checksum: bool,
) -> io::Result<()>
where
  T: AsyncWrite + Unpin + Send,
{
  if data.len() as u64 > limit {
    return Err(invalid("bulk message exceeds size limit"));
  }
  stream.write_all(&(data.len() as u64).to_be_bytes()).await?;
  let mut digest = checksum.then(Sha256::new);
  for chunk in data.chunks(CHUNK_MAX) {
    let raw_len = chunk.len();
    let raw = chunk.to_vec();
    let work = move || {
      if let Some(hasher) = digest.as_mut() {
        hasher.update(&raw);
      }
      let (encoding, encoded) = encode_chunk(raw)?;
      Ok::<_, io::Error>((encoding, encoded, digest))
    };
    let (encoding, encoded, next_digest) = if raw_len < COMPRESS_MIN {
      work()?
    } else {
      crate::background::run(chunk_work_class(raw_len), work).await??
    };
    digest = next_digest;
    let mut header = [0; 9];
    header[0] = encoding;
    header[1 .. 5].copy_from_slice(&(raw_len as u32).to_be_bytes());
    header[5 .. 9].copy_from_slice(&(encoded.len() as u32).to_be_bytes());
    stream.write_all(&header).await?;
    stream.write_all(&encoded).await?;
    metrics::counter!("rpc_bulk_raw_bytes_total", "direction" => "send").increment(raw_len as u64);
    metrics::counter!("rpc_bulk_wire_bytes_total", "direction" => "send")
      .increment(encoded.len() as u64 + header.len() as u64);
  }
  if let Some(digest) = digest {
    stream.write_all(&digest.finalize()).await?;
  }
  metrics::counter!("rpc_bulk_wire_bytes_total", "direction" => "send")
    .increment(8 + if checksum { SHA256_LEN as u64 } else { 0 });
  Ok(())
}

pub(crate) async fn read<T>(stream: &mut T, limit: u64, checksum: bool) -> io::Result<Vec<u8>>
where
  T: AsyncRead + Unpin + Send,
{
  let mut total = [0; 8];
  stream.read_exact(&mut total).await?;
  let total = u64::from_be_bytes(total);
  if total > limit {
    return Err(invalid("bulk message exceeds size limit"));
  }
  let mut remaining = total;
  let mut data = Vec::new();
  let mut digest = checksum.then(Sha256::new);
  while remaining > 0 {
    let mut header = [0; 9];
    stream.read_exact(&mut header).await?;
    let encoding = header[0];
    let raw_len = u32::from_be_bytes(header[1 .. 5].try_into().map_err(io::Error::other)?) as usize;
    let encoded_len =
      u32::from_be_bytes(header[5 .. 9].try_into().map_err(io::Error::other)?) as usize;
    if raw_len == 0
      || raw_len > CHUNK_MAX
      || raw_len as u64 > remaining
      || encoded_len == 0
      || encoded_len > CHUNK_MAX
      || !matches!(encoding, RAW | BROTLI)
    {
      return Err(invalid("invalid bulk chunk header"));
    }
    let mut encoded = vec![0; encoded_len];
    stream.read_exact(&mut encoded).await?;
    let inline = raw_len < COMPRESS_MIN || (encoding == RAW && digest.is_none());
    let work = move || {
      let decoded = decode_chunk(encoding, encoded, raw_len)?;
      if let Some(hasher) = digest.as_mut() {
        hasher.update(&decoded);
      }
      Ok::<_, io::Error>((decoded, digest))
    };
    let (decoded, next_digest) = if inline {
      work()?
    } else {
      crate::background::run(chunk_work_class(raw_len), work).await??
    };
    digest = next_digest;
    data.try_reserve(decoded.len()).map_err(io::Error::other)?;
    data.extend_from_slice(&decoded);
    remaining -= raw_len as u64;
    if remaining > 0 {
      tokio::task::yield_now().await;
    }
  }
  if let Some(digest) = digest {
    let mut expected = [0; SHA256_LEN];
    stream.read_exact(&mut expected).await?;
    let actual: [u8; SHA256_LEN] = digest.finalize().into();
    if expected != actual {
      metrics::counter!("rpc_bulk_checksum_failures_total").increment(1);
      return Err(invalid("bulk message SHA-256 checksum mismatch"));
    }
  }
  let mut trailing = [0];
  if stream.read(&mut trailing).await? != 0 {
    return Err(invalid("trailing bytes after bulk message"));
  }
  Ok(data)
}

fn chunk_work_class(raw_len: usize) -> crate::background::WorkClass {
  if raw_len >= 64 * 1024 {
    crate::background::WorkClass::Bulk
  } else {
    crate::background::WorkClass::Foreground
  }
}

#[cfg(test)]
mod tests {
  use futures::io::Cursor;

  use super::*;

  #[tokio::test]
  async fn compresses_multiple_chunks_and_preserves_bytes() {
    let data = b"bulk migration payload".repeat(CHUNK_MAX / 4);
    let mut stream = Cursor::new(Vec::new());
    write(&mut stream, data.clone(), SNAPSHOT_MAX, true)
      .await
      .unwrap();
    assert!(stream.get_ref().len() < data.len() / 10);
    stream.set_position(0);
    assert_eq!(read(&mut stream, SNAPSHOT_MAX, true).await.unwrap(), data);
  }

  #[tokio::test]
  async fn incompressible_and_empty_payloads_roundtrip() {
    let mut seed = 7_u64;
    let data: Vec<u8> = (0 .. CHUNK_MAX + 31)
      .map(|_| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u8
      })
      .collect();
    assert_eq!(encode_chunk(data[.. CHUNK_MAX].to_vec()).unwrap().0, RAW);
    for checksum in [false, true] {
      for payload in [Vec::new(), b"small".to_vec(), data.clone()] {
        let mut stream = Cursor::new(Vec::new());
        write(&mut stream, payload.clone(), SNAPSHOT_MAX, checksum)
          .await
          .unwrap();
        stream.set_position(0);
        assert_eq!(
          read(&mut stream, SNAPSHOT_MAX, checksum).await.unwrap(),
          payload
        );
      }
    }
  }

  #[tokio::test]
  async fn rejects_oversized_truncated_and_trailing_messages() {
    let mut stream = Cursor::new(Vec::new());
    assert!(write(&mut stream, vec![0; 11], 10, true).await.is_err());
    assert!(stream.get_ref().is_empty());
    write(&mut stream, vec![1; 100], 100, true).await.unwrap();
    let encoded = stream.into_inner();
    assert!(
      read(&mut Cursor::new(encoded.clone()), 99, true)
        .await
        .is_err()
    );
    assert!(
      read(&mut Cursor::new(&encoded[.. encoded.len() - 1]), 100, true)
        .await
        .is_err()
    );
    let mut trailing = encoded;
    trailing.push(0);
    assert!(read(&mut Cursor::new(trailing), 100, true).await.is_err());
  }

  #[tokio::test]
  async fn rejects_invalid_chunk_headers() {
    for (encoding, raw_len, encoded_len) in [
      (2_u8, 10_u32, 10_u32),
      (RAW, 0, 10),
      (RAW, CHUNK_MAX as u32 + 1, 10),
      (RAW, 11, 10),
      (RAW, 10, CHUNK_MAX as u32 + 1),
    ] {
      let mut encoded = 10_u64.to_be_bytes().to_vec();
      encoded.push(encoding);
      encoded.extend(raw_len.to_be_bytes());
      encoded.extend(encoded_len.to_be_bytes());
      assert!(read(&mut Cursor::new(encoded), 100, true).await.is_err());
    }
  }

  #[tokio::test(flavor = "current_thread")]
  async fn buffered_raw_chunks_yield_between_blocks() {
    let total = 2 * CHUNK_MAX;
    let mut encoded = (total as u64).to_be_bytes().to_vec();
    for _ in 0 .. 2 {
      encoded.push(RAW);
      encoded.extend((CHUNK_MAX as u32).to_be_bytes());
      encoded.extend((CHUNK_MAX as u32).to_be_bytes());
      encoded.extend(vec![42; CHUNK_MAX]);
    }
    let mut stream = Cursor::new(encoded);
    let receive = read(&mut stream, SNAPSHOT_MAX, false);
    futures::pin_mut!(receive);
    assert!(futures::poll!(receive.as_mut()).is_pending());
    assert_eq!(receive.await.unwrap(), vec![42; total]);
  }

  #[tokio::test]
  async fn checksum_matches_sha256sum_for_empty_and_small_payloads() {
    for (payload, expected) in [
      (
        Vec::new(),
        [
          0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f, 0xb9,
          0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b, 0x78, 0x52,
          0xb8, 0x55,
        ],
      ),
      (
        b"abc".to_vec(),
        [
          0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
          0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
          0x15, 0xad,
        ],
      ),
    ] {
      let mut stream = Cursor::new(Vec::new());
      write(&mut stream, payload.clone(), SNAPSHOT_MAX, true)
        .await
        .unwrap();
      let encoded = stream.get_ref();
      assert_eq!(&encoded[encoded.len() - SHA256_LEN ..], expected);
      stream.set_position(0);
      assert_eq!(
        read(&mut stream, SNAPSHOT_MAX, true).await.unwrap(),
        payload
      );
    }
  }

  #[tokio::test]
  async fn rejects_modified_raw_and_brotli_payloads() {
    for payload in [b"small data".to_vec(), vec![42; 4096]] {
      let mut stream = Cursor::new(Vec::new());
      write(&mut stream, payload.clone(), SNAPSHOT_MAX, true)
        .await
        .unwrap();
      let original = stream.into_inner();
      let mut modified = payload;
      modified[0] ^= 1;
      let mut stream = Cursor::new(Vec::new());
      write(&mut stream, modified, SNAPSHOT_MAX, true)
        .await
        .unwrap();
      let mut encoded = stream.into_inner();
      let trailer = encoded.len() - SHA256_LEN;
      encoded[trailer ..].copy_from_slice(&original[original.len() - SHA256_LEN ..]);
      let error = read(&mut Cursor::new(encoded), SNAPSHOT_MAX, true)
        .await
        .unwrap_err();
      assert_eq!(error.kind(), io::ErrorKind::InvalidData);
      assert!(error.to_string().contains("SHA-256 checksum mismatch"));
    }
  }

  #[tokio::test]
  async fn rejects_corrupt_checksum_and_missing_trailer() {
    for payload in [Vec::new(), b"small".to_vec()] {
      let mut stream = Cursor::new(Vec::new());
      write(&mut stream, payload, SNAPSHOT_MAX, true)
        .await
        .unwrap();
      let mut encoded = stream.into_inner();
      let trailer = encoded.len() - SHA256_LEN;
      let error = read(&mut Cursor::new(&encoded[.. trailer]), SNAPSHOT_MAX, true)
        .await
        .unwrap_err();
      assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
      *encoded.last_mut().unwrap() ^= 1;
      let error = read(&mut Cursor::new(encoded), SNAPSHOT_MAX, true)
        .await
        .unwrap_err();
      assert_eq!(error.kind(), io::ErrorKind::InvalidData);
      assert!(error.to_string().contains("SHA-256 checksum mismatch"));
    }
  }

  #[tokio::test]
  async fn rejects_reordered_chunks() {
    let mut data = vec![42; CHUNK_MAX];
    data.extend(vec![43; CHUNK_MAX]);
    let mut stream = Cursor::new(Vec::new());
    write(&mut stream, data, SNAPSHOT_MAX, true).await.unwrap();
    let encoded = stream.into_inner();
    let second = 17 + u32::from_be_bytes(encoded[13 .. 17].try_into().unwrap()) as usize;
    let trailer = encoded.len() - SHA256_LEN;
    let mut reordered = encoded[.. 8].to_vec();
    reordered.extend_from_slice(&encoded[second .. trailer]);
    reordered.extend_from_slice(&encoded[8 .. second]);
    reordered.extend_from_slice(&encoded[trailer ..]);
    let error = read(&mut Cursor::new(reordered), SNAPSHOT_MAX, true)
      .await
      .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("SHA-256 checksum mismatch"));
  }

  #[test]
  fn rejects_corrupt_compression_and_decompression_overflow() {
    assert!(decode_chunk(BROTLI, vec![0; 3], 100).is_err());
    let (encoding, compressed) = encode_chunk(vec![0; 4096]).unwrap();
    assert_eq!(encoding, BROTLI);
    assert!(decode_chunk(encoding, compressed.clone(), 100).is_err());
    assert!(decode_chunk(encoding, compressed, 5000).is_err());
  }
}
