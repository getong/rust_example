use std::future::Future;

use anyhow::Context;
use serde::de::DeserializeOwned;

pub fn authenticated_client_builder() -> anyhow::Result<reqwest::ClientBuilder> {
  let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
  if let Some(file) = std::env::var_os("OLPC_HTTP_TOKEN_FILE") {
    let token = std::fs::read_to_string(file).context("read OLPC_HTTP_TOKEN_FILE")?;
    let token = token.trim();
    anyhow::ensure!(
      (32 ..= 256).contains(&token.len()) && token.bytes().all(|byte| byte.is_ascii_graphic()),
      "HTTP credential file must contain a 32..256 byte token"
    );
    let mut authorization = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
      .map_err(|_| anyhow::anyhow!("invalid HTTP credential"))?;
    authorization.set_sensitive(true);
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::AUTHORIZATION, authorization);
    builder = builder.default_headers(headers);
  }
  if let Some(file) = std::env::var_os("OLPC_HTTP_CA_FILE") {
    let pem = std::fs::read(file).context("read OLPC_HTTP_CA_FILE")?;
    let certificate = reqwest::Certificate::from_pem(&pem).context("parse OLPC_HTTP_CA_FILE")?;
    builder = builder.add_root_certificate(certificate);
  }
  Ok(builder)
}

pub trait JsonResponseExt {
  fn sonic_json<T: DeserializeOwned>(self) -> impl Future<Output = anyhow::Result<T>> + Send;
}

impl JsonResponseExt for reqwest::Response {
  async fn sonic_json<T: DeserializeOwned>(self) -> anyhow::Result<T> {
    let bytes = self.bytes().await.context("read JSON response body")?;
    sonic_rs::from_slice(&bytes).context("decode JSON response body")
  }
}

#[cfg(test)]
mod tests {
  use serde::Deserialize;
  use sonic_rs::{JsonValueTrait, Value};

  use super::JsonResponseExt;

  #[derive(Debug, Deserialize, PartialEq)]
  struct Record {
    id: u64,
    config: Value,
  }

  #[tokio::test]
  async fn response_preserves_nested_json_and_large_integers() -> anyhow::Result<()> {
    let body = r#"{"id":18446744073709551615,"config":{"name":"测试","enabled":true,"optional":null,"values":[-1,1.25,{},[]]}}"#;
    let response = reqwest::Response::from(axum::http::Response::new(body));
    let record: Record = response.sonic_json().await?;
    assert_eq!(record.id, u64::MAX);
    assert_eq!(record.config["name"].as_str(), Some("测试"));
    assert_eq!(record.config["enabled"].as_bool(), Some(true));
    assert!(record.config["optional"].is_null());
    assert_eq!(record.config["values"], sonic_rs::json!([-1, 1.25, {}, []]));
    Ok(())
  }

  #[tokio::test]
  async fn response_rejects_invalid_json_utf8_and_record_types() {
    for body in [
      b"".as_slice(),
      b"{broken}",
      b"{} trailing",
      b"{\"id\":\"wrong type\",\"config\":{}}",
      b"{\"id\":1,\"config\":\"\xff\"}",
    ] {
      let response = reqwest::Response::from(axum::http::Response::new(body));
      let error = response.sonic_json::<Record>().await.unwrap_err();
      assert_eq!(error.to_string(), "decode JSON response body");
    }
  }
}
