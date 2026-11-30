//! Versioned ML-KEM-768 / HKDF-SHA256 / AES-256-GCM envelope.
//! BLAKE2s-256 binds the public key, encapsulation and caller context.
//! This example protocol has not received an independent security audit.
use aws_lc_rs::{
  aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
  hkdf,
  kem::{Ciphertext, DecapsulationKey, EncapsulationKey, ML_KEM_768},
};
use blake2::{Blake2s256, Digest};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: &[u8; 8] = b"PQB2\x01\x01\x00\x00";
pub const HEADER_LEN: usize = 8 + 1088;
pub const OVERHEAD: usize = HEADER_LEN + 16;
// Conservative per-message bound; callers should also limit incoming transport frames.
pub const MAX_PLAINTEXT_LEN: usize = 64 * 1024 * 1024;

/// Deliberately uniform error: no distinction between invalid keys and authentication failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CryptoError;
impl std::fmt::Display for CryptoError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("invalid input or cryptographic operation failed")
  }
}
impl std::error::Error for CryptoError {}
impl From<aws_lc_rs::error::Unspecified> for CryptoError {
  fn from(_: aws_lc_rs::error::Unspecified) -> Self {
    Self
  }
}

/// Reuse this parsed key across messages. Obtain it through an authenticated channel.
pub struct RecipientPublicKey {
  key: EncapsulationKey,
  fingerprint: [u8; 32],
}
impl RecipientPublicKey {
  pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
    let key = EncapsulationKey::new(&ML_KEM_768, bytes).map_err(|_| CryptoError)?;
    Ok(Self {
      key,
      fingerprint: Blake2s256::digest(bytes).into(),
    })
  }
  pub fn to_bytes(&self) -> Result<Vec<u8>, CryptoError> {
    Ok(self.key.key_bytes()?.as_ref().to_vec())
  }
  /// Encrypts the owned plaintext allocation in place; appends a 16-byte tag.
  /// Each call uses a fresh KEM encapsulation and derives a fresh key/nonce pair.
  pub fn seal(
    &self,
    mut plaintext: Vec<u8>,
    context: &[u8],
  ) -> Result<EncryptedMessage, CryptoError> {
    let result = (|| {
      if plaintext.len() > MAX_PLAINTEXT_LEN {
        return Err(CryptoError);
      }
      let (ct, shared) = self.key.encapsulate()?;
      let mut header = [0u8; HEADER_LEN];
      header[.. 8].copy_from_slice(MAGIC);
      header[8 ..].copy_from_slice(ct.as_ref());
      let binding = transcript(&self.fingerprint, &header, context);
      let (key, nonce) = derive(shared.as_ref(), &binding)?;
      key.seal_in_place_append_tag(nonce, Aad::from(binding), &mut plaintext)?;
      Ok(header)
    })();
    match result {
      Ok(header) => Ok(EncryptedMessage {
        header,
        body: plaintext,
      }),
      Err(error) => {
        plaintext.zeroize();
        Err(error)
      }
    }
  }
}

/// Secret key remains inside AWS-LC. This type intentionally has no Debug/Clone/serialization.
pub struct RecipientSecretKey {
  key: DecapsulationKey,
  fingerprint: [u8; 32],
}
impl RecipientSecretKey {
  pub fn generate() -> Result<(Self, RecipientPublicKey), CryptoError> {
    let key = DecapsulationKey::generate(&ML_KEM_768)?;
    let public = key.encapsulation_key()?;
    let fingerprint = Blake2s256::digest(public.key_bytes()?.as_ref()).into();
    Ok((
      Self { key, fingerprint },
      RecipientPublicKey {
        key: public,
        fingerprint,
      },
    ))
  }
  /// Authenticates before returning plaintext. On any error the body is wiped.
  pub fn open(
    &self,
    mut message: EncryptedMessage,
    context: &[u8],
  ) -> Result<Vec<u8>, CryptoError> {
    let result = (|| {
      message.validate()?;
      let shared = self
        .key
        .decapsulate(Ciphertext::from(&message.header[8 ..]))?;
      let binding = transcript(&self.fingerprint, &message.header, context);
      let (key, nonce) = derive(shared.as_ref(), &binding)?;
      let len = key
        .open_in_place(nonce, Aad::from(binding), &mut message.body)?
        .len();
      Ok(len)
    })();
    match result {
      Ok(len) => {
        message.body.truncate(len);
        Ok(message.body)
      }
      Err(error) => {
        message.body.zeroize();
        Err(error)
      }
    }
  }
}

/// Wire format: fixed 1096-byte header, AES-GCM ciphertext, 16-byte tag.
/// Header and body can be sent separately (vectored I/O) without a concatenation copy.
pub struct EncryptedMessage {
  header: [u8; HEADER_LEN],
  body: Vec<u8>,
}
impl EncryptedMessage {
  fn validate(&self) -> Result<(), CryptoError> {
    if &self.header[.. 8] != MAGIC
      || self.body.len() < 16
      || self.body.len() - 16 > MAX_PLAINTEXT_LEN
    {
      return Err(CryptoError);
    }
    Ok(())
  }
  pub fn as_parts(&self) -> (&[u8], &[u8]) {
    (&self.header, &self.body)
  }
  pub fn to_bytes(&self) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_LEN + self.body.len());
    bytes.extend_from_slice(&self.header);
    bytes.extend_from_slice(&self.body);
    bytes
  }
  /// Checks size before allocating. Limit frames at the transport layer too.
  pub fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
    if bytes.len() < OVERHEAD || bytes.len() > MAX_PLAINTEXT_LEN + OVERHEAD || &bytes[.. 8] != MAGIC
    {
      return Err(CryptoError);
    }
    let mut header = [0u8; HEADER_LEN];
    header.copy_from_slice(&bytes[.. HEADER_LEN]);
    Ok(Self {
      header,
      body: bytes[HEADER_LEN ..].to_vec(),
    })
  }
}

fn transcript(fingerprint: &[u8; 32], header: &[u8; HEADER_LEN], context: &[u8]) -> [u8; 32] {
  let mut hash = Blake2s256::new();
  hash.update(b"PQB2/v1/transcript\0");
  hash.update(fingerprint);
  hash.update(header);
  hash.update((context.len() as u64).to_le_bytes());
  hash.update(context);
  hash.finalize().into()
}
struct KeyMaterialLen;
impl hkdf::KeyType for KeyMaterialLen {
  fn len(&self) -> usize {
    44
  }
}
fn derive(secret: &[u8], binding: &[u8; 32]) -> Result<(LessSafeKey, Nonce), CryptoError> {
  let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, binding).extract(secret);
  let info = [b"PQB2/v1/AES-256-GCM/key+nonce".as_slice()];
  let mut material = Zeroizing::new([0u8; 44]);
  prk.expand(&info, KeyMaterialLen)?.fill(material.as_mut())?;
  let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &material[.. 32])?);
  let nonce = Nonce::try_assume_unique_for_key(&material[32 ..])?;
  Ok((key, nonce))
}
