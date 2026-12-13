use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::config::{SearchConfig, http_client};

pub struct Embedder {
  http: reqwest::Client,
  url: reqwest::Url,
  model: String,
  api_key: Option<String>,
  instruction: String,
  dimension: usize,
}

impl Embedder {
  pub fn new(config: &SearchConfig, timeout: Duration) -> Result<Self> {
    Ok(Self {
      http: http_client(&config.embedding_url, timeout)?,
      url: config.embedding_url.clone(),
      model: config.embedding_model.clone(),
      api_key: config.embedding_api_key.clone(),
      instruction: config.embedding_instruction.clone(),
      dimension: config.dimension,
    })
  }

  pub async fn embed(&self, query: &str) -> Result<Vec<f32>> {
    ensure!(!query.trim().is_empty(), "搜索问题不能为空");
    let input = if self.instruction.is_empty() {
      query.to_owned()
    } else {
      format!("Instruct: {}\nQuery: {query}", self.instruction)
    };
    let mut request = self.http.post(self.url.clone()).json(&json!({
      "model": self.model,
      "input": input,
      "encoding_format": "float"
    }));
    if let Some(key) = &self.api_key {
      request = request.bearer_auth(key);
    }
    let response = request
      .send()
      .await
      .context("无法连接 embedding 服务；请先启动参考项目的 embedding_server.py 并检查 /health")?;
    let response = response
      .error_for_status()
      .context("embedding 服务返回错误状态")?;
    let body = response
      .json::<Value>()
      .await
      .context("embedding 响应不是有效 JSON")?;
    parse_embedding(&body, self.dimension)
  }
}

pub(crate) fn parse_embedding(body: &Value, dimension: usize) -> Result<Vec<f32>> {
  let values = body
    .pointer("/data/0/embedding")
    .and_then(Value::as_array)
    .context("embedding 响应缺少 data[0].embedding 数组")?;
  ensure!(
    values.len() == dimension,
    "embedding 应为 {dimension} 维，实际 {} 维；必须与入库模型一致",
    values.len()
  );
  let vector = values
    .iter()
    .map(|value| {
      let number = value.as_f64().context("embedding 包含非数值")? as f32;
      ensure!(number.is_finite(), "embedding 包含非有限值或超出 f32 范围");
      Ok(number)
    })
    .collect::<Result<Vec<_>>>()?;
  ensure!(
    vector.iter().any(|value| *value != 0.0),
    "embedding 不能是零向量"
  );
  Ok(vector)
}
