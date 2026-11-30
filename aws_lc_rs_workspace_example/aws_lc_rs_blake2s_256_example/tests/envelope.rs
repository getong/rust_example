use aws_lc_rs_blake2s_256_example::*;

#[test]
fn round_trip_and_wire_sizes() {
  let (sk, pk) = RecipientSecretKey::generate().unwrap();
  let pk = RecipientPublicKey::from_bytes(&pk.to_bytes().unwrap()).unwrap();
  assert_eq!(pk.to_bytes().unwrap().len(), 1184);
  for size in [0, 1, 15, 16, 17, 4096, 1024 * 1024] {
    let data: Vec<u8> = (0 .. size).map(|i| i as u8).collect();
    let wire = pk.seal(data.clone(), b"ctx").unwrap().to_bytes();
    assert_eq!(wire.len(), size + OVERHEAD);
    assert_eq!(
      sk.open(EncryptedMessage::from_bytes(&wire).unwrap(), b"ctx")
        .unwrap(),
      data
    );
  }
}

#[test]
fn rejects_tampering_wrong_key_and_wrong_context() {
  let (sk, pk) = RecipientSecretKey::generate().unwrap();
  let (wrong, _) = RecipientSecretKey::generate().unwrap();
  let wire = pk.seal(b"secret data".to_vec(), b"ctx").unwrap().to_bytes();
  // Every byte of the envelope is covered: magic, version, suite, reserved,
  // all KEM bytes, payload and tag.
  for index in 0 .. wire.len() {
    let mut tampered = wire.clone();
    tampered[index] ^= 1;
    if let Ok(message) = EncryptedMessage::from_bytes(&tampered) {
      assert!(sk.open(message, b"ctx").is_err(), "accepted byte {index}");
    }
  }
  assert!(
    wrong
      .open(EncryptedMessage::from_bytes(&wire).unwrap(), b"ctx")
      .is_err()
  );
  assert!(
    sk.open(EncryptedMessage::from_bytes(&wire).unwrap(), b"other")
      .is_err()
  );
  for len in 0 .. wire.len() {
    if let Ok(message) = EncryptedMessage::from_bytes(&wire[.. len]) {
      assert!(sk.open(message, b"ctx").is_err());
    }
  }
  let mut appended = wire.clone();
  appended.push(0);
  assert!(
    sk.open(EncryptedMessage::from_bytes(&appended).unwrap(), b"ctx")
      .is_err()
  );
}

#[test]
fn randomized_encapsulation_and_invalid_public_keys() {
  let (_, pk) = RecipientSecretKey::generate().unwrap();
  let a = pk.seal(vec![42; 32], b"").unwrap().to_bytes();
  let b = pk.seal(vec![42; 32], b"").unwrap().to_bytes();
  assert_ne!(&a[8 .. HEADER_LEN], &b[8 .. HEADER_LEN]);
  for size in [0, 1, 1183, 1185] {
    assert!(RecipientPublicKey::from_bytes(&vec![0; size]).is_err());
  }
}
