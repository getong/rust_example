use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct User {
  pub id: i64,
  pub name: String,
  pub email: String,
}

#[derive(Deserialize)]
struct UserKey {
  id: i64,
}

#[derive(Deserialize)]
struct Envelope {
  op: String,
  before: Option<UserKey>,
  after: Option<User>,
}

#[derive(Debug, PartialEq)]
pub enum Change {
  Upsert(User),
  Delete(i64),
  Tombstone,
}

impl Change {
  pub fn operation(&self) -> &'static str {
    match self {
      Self::Upsert(_) => "upsert",
      Self::Delete(_) => "delete",
      Self::Tombstone => "tombstone",
    }
  }
}

pub fn decode(payload: Option<&[u8]>, key: Option<&[u8]>) -> Result<Change> {
  let Some(payload) = payload else {
    return Ok(Change::Tombstone);
  };
  let envelope: Envelope =
    serde_json::from_slice(payload).context("parse Debezium JSON envelope")?;
  match envelope.op.as_str() {
    "c" | "u" | "r" => Ok(Change::Upsert(
      envelope.after.context("upsert event has no after row")?,
    )),
    "d" => {
      let row_key = match envelope.before {
        Some(before) => before,
        None => serde_json::from_slice(key.context("delete event has neither before nor key")?)
          .context("parse delete event key")?,
      };
      Ok(Change::Delete(row_key.id))
    }
    operation => bail!("unsupported Debezium operation: {operation}"),
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  #[test]
  fn snapshot_insert_and_update_use_after_row() -> Result<()> {
    for operation in ["r", "c", "u"] {
      let payload = serde_json::to_vec(&json!({
          "op": operation,
          "before": {"id": 1},
          "after": {"id": 1, "name": "Alice", "email": "alice@example.com"}
      }))?;
      assert_eq!(
        decode(Some(&payload), None)?,
        Change::Upsert(User {
          id: 1,
          name: "Alice".into(),
          email: "alice@example.com".into()
        })
      );
    }
    Ok(())
  }

  #[test]
  fn delete_uses_before_or_message_key() -> Result<()> {
    assert_eq!(
      decode(Some(br#"{"op":"d","before":{"id":7}}"#), None)?,
      Change::Delete(7)
    );
    assert_eq!(
      decode(Some(br#"{"op":"d","before":null}"#), Some(br#"{"id":8}"#))?,
      Change::Delete(8)
    );
    Ok(())
  }

  #[test]
  fn tombstone_is_a_noop_even_if_key_is_invalid() -> Result<()> {
    assert_eq!(decode(None, Some(b"invalid"))?, Change::Tombstone);
    Ok(())
  }

  #[test]
  fn invalid_events_fail_instead_of_being_skipped() {
    for payload in [
      b"invalid".as_slice(),
      br#"{"op":"c","after":null}"#,
      br#"{"op":"d","before":null}"#,
      br#"{"op":"t"}"#,
      br#"{"payload":{"op":"c"},"schema":{}}"#,
    ] {
      assert!(decode(Some(payload), None).is_err());
    }
  }
}
