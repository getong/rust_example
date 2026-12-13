use std::collections::HashMap;

use qdrant_client::{Payload, qdrant::ScoredPoint};
use serde_json::{Value, json};
use tokio::{
  io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
  net::TcpListener,
};

use crate::{
  Options,
  agent::ChatAgent,
  config::Config,
  embedding::{Embedder, parse_embedding},
  search::{SearchArgs, source},
};

fn config(values: &[(&str, &str)], chat_only: bool) -> anyhow::Result<Config> {
  Config::from_lookup(chat_only, |key| {
    values
      .iter()
      .find(|(name, _)| *name == key)
      .map(|(_, value)| (*value).to_owned())
      .or_else(|| (key == "DEEPSEEK_API_KEY").then(|| "test-key".into()))
  })
}

#[test]
fn validates_configuration_without_mutating_environment() {
  let defaults = config(&[], false).unwrap();
  let search = defaults.search.unwrap();
  assert_eq!(search.docs_collection, "ue58_rag_docs");
  assert_eq!(search.engine_collection, "ue58_rag_engine");
  assert_eq!(search.dimension, 1024);
  assert_eq!(search.top_k, 5);
  assert!(Config::from_lookup(true, |_| None).is_err());
  for pair in [
    ("DEEPSEEK_API_KEY", "your_deepseek_api_key_here"),
    ("DEEPSEEK_API_KEY", " "),
    ("DEEPSEEK_BASE_URL", "file:///tmp/test"),
    ("QDRANT_URL", "not-a-url"),
    ("EMBEDDING_URL", "ftp://localhost"),
    ("EMBEDDING_DIMENSION", "0"),
    ("QDRANT_TOP_K", "11"),
    ("QDRANT_CHUNK_CHARS", "0"),
    ("CHAT_HISTORY_TURNS", "0"),
    ("REQUEST_TIMEOUT_SECS", "bad"),
    ("AGENT_MAX_TOOL_ROUNDS", "17"),
  ] {
    assert!(config(&[pair], false).is_err(), "accepted {pair:?}");
  }
  assert!(
    config(
      &[("EMBEDDING_URL", "invalid"), ("QDRANT_URL", "invalid")],
      true
    )
    .unwrap()
    .search
    .is_none()
  );
  assert_eq!(
    config(&[("EMBEDDING_INSTRUCTION", "")], false)
      .unwrap()
      .search
      .unwrap()
      .embedding_instruction,
    ""
  );
}

#[test]
fn rejects_invalid_vectors_before_qdrant_query() {
  assert_eq!(
    parse_embedding(&json!({"data": [{"embedding": [0.5, -0.25]}]}), 2).unwrap(),
    vec![0.5, -0.25]
  );
  for body in [
    json!({}),
    json!({"data": []}),
    json!({"data": [{"embedding": [1]}]}),
    json!({"data": [{"embedding": [0, 0]}]}),
    json!({"data": [{"embedding": ["bad", 1]}]}),
    json!({"data": [{"embedding": [1e100, 1]}]}),
  ] {
    assert!(parse_embedding(&body, 2).is_err(), "accepted {body}");
  }
}

#[test]
fn formats_sources_with_stable_citations_and_unicode_limits() {
  let payload: Payload = json!({"id": "chunk-42", "text": "中文😀正文", "title": "标题", "url": "https://example.com/docs"}).try_into().unwrap();
  let point = ScoredPoint {
    id: Some(42u64.into()),
    score: 0.9,
    payload: HashMap::from(payload),
    ..Default::default()
  };
  let result = source(&point, "ue58_rag_docs", 3);
  assert_eq!(result["citation"], "[ue58_rag_docs:42]");
  assert_eq!(result["text"], "中文😀");
  assert_eq!(result["chunk_id"], "chunk-42");
  assert_eq!(result["truncated"], true);
  assert_eq!(result["file_path"], "");
  assert_eq!(source(&point, "ue58_rag_docs", 10)["truncated"], false);
}

#[test]
fn limits_tool_arguments_to_known_partitions() {
  assert!(
    serde_json::from_value::<SearchArgs>(json!({"query": "delegates", "split": "docs"})).is_ok()
  );
  for args in [
    json!({"query": "delegates", "split": "other_collection"}),
    json!({"query": "delegates"}),
    json!({"query": "delegates", "split": "docs", "extra": true}),
  ] {
    assert!(serde_json::from_value::<SearchArgs>(args).is_err());
  }
}

#[test]
fn parses_cli_options_and_rejects_incomplete_questions() {
  let options = Options::parse(["--chat-only", "--ask", "你好"].map(str::to_owned)).unwrap();
  assert!(options.chat_only);
  assert_eq!(options.question.as_deref(), Some("你好"));
  for args in [
    vec!["--ask"],
    vec!["--ask", " "],
    vec!["--unknown"],
    vec!["--ask", "a", "--ask", "b"],
  ] {
    assert!(Options::parse(args.into_iter().map(str::to_owned)).is_err());
  }
}

fn reply(message: Value, finish: &str) -> Value {
  json!({
    "id": "mock-completion", "object": "chat.completion", "created": 1,
    "model": "deepseek-v4-flash",
    "choices": [{"index": 0, "message": message, "finish_reason": finish}],
    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
  })
}

async fn mock_deepseek(responses: Vec<Value>) -> (String, tokio::task::JoinHandle<Vec<Value>>) {
  let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
  let url = format!("http://{}", listener.local_addr().unwrap());
  let server = tokio::spawn(async move {
    tokio::time::timeout(std::time::Duration::from_secs(15), async move {
      let mut requests = Vec::new();
      for response in responses {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut content_length = 0;
        loop {
          let mut line = String::new();
          assert!(reader.read_line(&mut line).await.unwrap() > 0);
          if line == "\r\n" {
            break;
          }
          if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
          {
            content_length = value.trim().parse().unwrap();
          }
        }
        let mut body = vec![0; content_length];
        reader.read_exact(&mut body).await.unwrap();
        requests.push(serde_json::from_slice(&body).unwrap());
        let body = response.to_string();
        let output = format!(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: \
           close\r\n\r\n{body}",
          body.len()
        );
        reader.get_mut().write_all(output.as_bytes()).await.unwrap();
      }
      requests
    })
    .await
    .unwrap()
  });
  (url, server)
}

#[tokio::test]
async fn preserves_tool_protocol_reasoning_and_complete_history_turns() {
  let (url, server) = mock_deepseek(vec![
    reply(json!({"role": "assistant", "content": null, "reasoning_content": "search first", "tool_calls": [{"id": "call-1", "type": "function", "function": {"name": "search_ue58", "arguments": "{\"query\":\"delegates\",\"split\":\"invalid\"}"}}]}), "tool_calls"),
    reply(json!({"role": "assistant", "content": "依据不足"}), "stop"),
    reply(json!({"role": "assistant", "content": "第二轮回答"}), "stop"),
    reply(json!({"role": "assistant", "content": "第三轮回答"}), "stop"),
    reply(json!({"role": "assistant", "content": "清空后回答"}), "stop"),
  ]).await;
  let settings = config(
    &[
      ("DEEPSEEK_BASE_URL", &url),
      ("CHAT_HISTORY_TURNS", "1"),
      ("AGENT_MAX_TOOL_ROUNDS", "1"),
    ],
    false,
  )
  .unwrap();
  let mut agent = ChatAgent::new(&settings).unwrap();
  assert_eq!(agent.ask("第一问").await.unwrap(), "依据不足");
  assert_eq!(agent.ask("第二问").await.unwrap(), "第二轮回答");
  assert_eq!(agent.ask("第三问").await.unwrap(), "第三轮回答");
  agent.clear();
  agent.ask("清空后提问").await.unwrap();
  let requests = server.await.unwrap();
  assert_eq!(requests[0]["tools"][0]["function"]["name"], "search_ue58");
  assert_eq!(requests[1]["tool_choice"], "none");
  let messages = requests[1]["messages"].as_array().unwrap();
  assert_eq!(messages[1]["content"], "第一问");
  assert_eq!(messages[2]["tool_calls"][0]["id"], "call-1");
  assert_eq!(messages[2]["reasoning_content"], "search first");
  assert_eq!(messages[3]["role"], "tool");
  assert_eq!(messages[3]["tool_call_id"], "call-1");
  assert!(messages[3]["content"].as_str().unwrap().contains("error"));
  assert_eq!(requests[2]["messages"].as_array().unwrap().len(), 6);
  assert_eq!(requests[3]["messages"].as_array().unwrap().len(), 4);
  assert_eq!(requests[3]["messages"][1]["content"], "第二问");
  assert_eq!(requests[4]["messages"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn failed_turns_do_not_pollute_followup_history() {
  let (url, server) = mock_deepseek(vec![
    reply(
      json!({"role": "assistant", "content": "blocked"}),
      "content_filter",
    ),
    reply(json!({"role": "assistant", "content": "success"}), "stop"),
  ])
  .await;
  let settings = config(&[("DEEPSEEK_BASE_URL", &url)], true).unwrap();
  let mut agent = ChatAgent::new(&settings).unwrap();
  assert!(agent.ask("失败的问题").await.is_err());
  assert_eq!(agent.ask("重新提问").await.unwrap(), "success");
  let requests = server.await.unwrap();
  assert_eq!(requests[1]["messages"].as_array().unwrap().len(), 2);
  assert_eq!(requests[1]["messages"][1]["content"], "重新提问");
  assert!(requests[1].get("tools").is_none());
}

#[tokio::test]
async fn embedding_requests_use_configured_model_and_query_instruction() {
  let (url, server) = mock_deepseek(vec![
    json!({"data": [{"embedding": [0.5, 0.25]}]}),
    json!({"data": [{"embedding": [0.5, 0.25]}]}),
  ])
  .await;
  let mut settings = config(
    &[("EMBEDDING_URL", &url), ("EMBEDDING_DIMENSION", "2")],
    false,
  )
  .unwrap()
  .search
  .unwrap();
  let timeout = std::time::Duration::from_secs(5);
  let embedder = Embedder::new(&settings, timeout).unwrap();
  assert_eq!(embedder.embed("委托").await.unwrap(), vec![0.5, 0.25]);
  settings.embedding_instruction.clear();
  let embedder = Embedder::new(&settings, timeout).unwrap();
  embedder.embed("源码").await.unwrap();
  let requests = server.await.unwrap();
  assert_eq!(requests[0]["model"], "Qwen/Qwen3-Embedding-0.6B");
  assert_eq!(
    requests[0]["input"],
    "Instruct: Given an Unreal Engine question, retrieve relevant documentation and source \
     code.\nQuery: 委托"
  );
  assert_eq!(requests[0]["encoding_format"], "float");
  assert_eq!(requests[1]["input"], "源码");
}

#[tokio::test]
async fn refuses_tool_calls_after_budget_and_rolls_back_the_turn() {
  let tool = reply(
    json!({"role": "assistant", "content": null, "tool_calls": [{"id": "call-budget", "type": "function", "function": {"name": "unknown_tool", "arguments": "{}"}}]}),
    "tool_calls",
  );
  let (url, server) = mock_deepseek(vec![
    tool.clone(),
    tool,
    reply(
      json!({"role": "assistant", "content": "retry succeeded"}),
      "stop",
    ),
  ])
  .await;
  let settings = config(
    &[("DEEPSEEK_BASE_URL", &url), ("AGENT_MAX_TOOL_ROUNDS", "1")],
    false,
  )
  .unwrap();
  let mut agent = ChatAgent::new(&settings).unwrap();
  assert!(
    agent
      .ask("无限检索")
      .await
      .unwrap_err()
      .to_string()
      .contains("轮数上限")
  );
  assert_eq!(agent.ask("重试").await.unwrap(), "retry succeeded");
  let requests = server.await.unwrap();
  assert_eq!(requests[1]["tool_choice"], "none");
  assert_eq!(requests[2]["messages"].as_array().unwrap().len(), 2);
}
