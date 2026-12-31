/// Mask opaque network values before tracing formats them. Peer-controlled
/// errors can contain credentials, KV values or task payloads, so replacing
/// selected substrings after formatting is insufficient.
pub(crate) fn redacted<Value: ?Sized>(_: &Value) -> &'static str {
  "[REDACTED]"
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn opaque_values_are_never_formatted() {
    struct MustNotFormat;

    impl std::fmt::Display for MustNotFormat {
      fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        panic!("sensitive formatter must not run")
      }
    }

    for secret in [
      "Authorization: Bearer token-secret",
      "private-key-secret",
      "kv-value-secret",
      "task-payload-secret",
    ] {
      assert_eq!(redacted(secret), "[REDACTED]");
    }
    assert_eq!(redacted(&MustNotFormat), "[REDACTED]");
  }
}
