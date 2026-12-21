use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Clone, Copy)]
pub enum FieldKind {
  Text,
  Keyword,
  Unsigned,
  Float,
}

impl FieldKind {
  pub fn label(self) -> &'static str {
    match self {
      Self::Text => "TEXT",
      Self::Keyword => "STRING",
      Self::Unsigned => "U64",
      Self::Float => "F64",
    }
  }
}

#[derive(Clone, Copy)]
pub struct FieldSpec {
  pub name: &'static str,
  pub kind: FieldKind,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
  pub total: usize,
  pub rows: Vec<Map<String, Value>>,
}
