use std::{env, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::Url;

pub struct Config {
  pub api_key: String,
  pub base_url: String,
  pub model: String,
  pub timeout: Duration,
  pub history_turns: usize,
  pub tool_rounds: usize,
  pub search: Option<SearchConfig>,
}

pub struct SearchConfig {
  pub qdrant_url: String,
  pub qdrant_api_key: Option<String>,
  pub docs_collection: String,
  pub engine_collection: String,
  pub embedding_url: Url,
  pub embedding_model: String,
  pub embedding_api_key: Option<String>,
  pub embedding_instruction: String,
  pub dimension: usize,
  pub top_k: u64,
  pub chunk_chars: usize,
}

impl Config {
  pub fn from_env(chat_only: bool) -> Result<Self> {
    Self::from_lookup(chat_only, |key| env::var(key).ok())
  }

  pub(crate) fn from_lookup(chat_only: bool, get: impl Fn(&str) -> Option<String>) -> Result<Self> {
    let text = |key, default: &str| -> Result<String> {
      let value = get(key).unwrap_or_else(|| default.to_owned());
      ensure!(!value.trim().is_empty(), "{key} 不能为空");
      Ok(value.trim().to_owned())
    };
    let number = |key, default: usize, maximum: usize| -> Result<usize> {
      let value = text(key, &default.to_string())?
        .parse::<usize>()
        .with_context(|| format!("{key} 必须是正整数"))?;
      ensure!(
        (1 ..= maximum).contains(&value),
        "{key} 必须在 1..={maximum} 之间"
      );
      Ok(value)
    };
    let api_key = text("DEEPSEEK_API_KEY", "")
      .context("请在 chat_agent/.env 或环境变量中设置 DEEPSEEK_API_KEY")?;
    ensure!(
      api_key != "your_deepseek_api_key_here",
      "请替换 DEEPSEEK_API_KEY 占位值"
    );
    let base_url = text("DEEPSEEK_BASE_URL", "https://api.deepseek.com")?;
    parse_url("DEEPSEEK_BASE_URL", &base_url)?;
    let search = if chat_only {
      None
    } else {
      let qdrant_url = text("QDRANT_URL", "http://localhost:6334")?;
      parse_url("QDRANT_URL", &qdrant_url)?;
      Some(SearchConfig {
        qdrant_url,
        qdrant_api_key: get("QDRANT_API_KEY").filter(|value| !value.trim().is_empty()),
        docs_collection: text("QDRANT_DOCS_COLLECTION", "ue58_rag_docs")?,
        engine_collection: text("QDRANT_ENGINE_COLLECTION", "ue58_rag_engine")?,
        embedding_url: parse_url(
          "EMBEDDING_URL",
          &text("EMBEDDING_URL", "http://127.0.0.1:8000/v1/embeddings")?,
        )?,
        embedding_model: text("EMBEDDING_MODEL", "Qwen/Qwen3-Embedding-0.6B")?,
        embedding_api_key: get("EMBEDDING_API_KEY").filter(|value| !value.trim().is_empty()),
        embedding_instruction: get("EMBEDDING_INSTRUCTION").unwrap_or_else(|| {
          "Given an Unreal Engine question, retrieve relevant documentation and source code.".into()
        }),
        dimension: number("EMBEDDING_DIMENSION", 1024, 65536)?,
        top_k: number("QDRANT_TOP_K", 5, 10)? as u64,
        chunk_chars: number("QDRANT_CHUNK_CHARS", 3000, 10000)?,
      })
    };
    Ok(Self {
      api_key,
      base_url,
      model: text(
        "DEEPSEEK_MODEL",
        rig_core::providers::deepseek::DEEPSEEK_V4_FLASH,
      )?,
      timeout: Duration::from_secs(number("REQUEST_TIMEOUT_SECS", 120, 3600)? as u64),
      history_turns: number("CHAT_HISTORY_TURNS", 10, 100)?,
      tool_rounds: number("AGENT_MAX_TOOL_ROUNDS", 4, 16)?,
      search,
    })
  }
}

fn parse_url(key: &str, value: &str) -> Result<Url> {
  let url = Url::parse(value).with_context(|| format!("{key} 不是有效 URL"))?;
  ensure!(
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
    "{key} 必须使用 http 或 https"
  );
  Ok(url)
}

pub fn http_client(url: &Url, timeout: Duration) -> Result<reqwest::Client> {
  let mut builder = reqwest::Client::builder()
    .connect_timeout(Duration::from_secs(10))
    .timeout(timeout);
  let host = url.host_str().unwrap_or_default();
  if host.eq_ignore_ascii_case("localhost")
    || host
      .trim_matches(['[', ']'])
      .parse::<std::net::IpAddr>()
      .is_ok_and(|address| address.is_loopback())
  {
    builder = builder.no_proxy();
  }
  builder.build().context("无法创建 HTTP 客户端")
}
