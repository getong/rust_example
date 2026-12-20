use frostem::{Algorithm, Stemmer, UnknownAlgorithm};

fn main() -> Result<(), UnknownAlgorithm> {
  let english = Stemmer::new(Algorithm::English);

  println!("=== 1. 英语词干提取：把单词的不同形式归一化 ===");
  for word in [
    "run",
    "runs",
    "running",
    "runner",
    "connected",
    "connecting",
    "connections",
    "studies",
    "studying",
  ] {
    println!("{word:12} -> {}", english.stem(word));
  }

  println!("\n=== 2. 通过语言名称或别名选择算法 ===");
  for (language, word) in [
    ("en", "Running"),
    ("de", "Automaten"),
    ("fr", "mangeaient"),
    ("es", "hablando"),
  ] {
    let stemmer = Stemmer::try_from_name(language)?;
    let normalized = word.to_lowercase();
    println!(
      "{language} ({:7}): {word:12} -> {}",
      stemmer.algorithm().name(),
      stemmer.stem(&normalized)
    );
  }
  println!("本次构建启用了 {} 种词干算法。", Algorithm::all().len());

  println!("\n=== 3. 搜索示例：查询 running ===");
  let documents = [
    "I run every morning.",
    "She is running in the park.",
    "He runs after work.",
    "We enjoy reading books.",
  ];
  let query = "running";

  for (label, stemmer) in [("原始词匹配", None), ("词干匹配", Some(&english))] {
    let matches = search(&documents, query, stemmer);
    println!("\n{label}：命中 {} 篇", matches.len());
    for document in matches {
      println!("  {document}");
    }
  }

  println!("\n建索引和查询时使用相同的词干算法，running 就能匹配 run / runs。");
  println!("词干不一定是完整单词，也不保证语义相同；runner 并不会变成 run。");
  Ok(())
}

fn tokens(text: &str, stemmer: Option<&Stemmer>) -> Vec<String> {
  text
    .split(|character: char| !character.is_alphabetic())
    .filter(|word| !word.is_empty())
    .map(|word| {
      let normalized = word.to_lowercase();
      match stemmer {
        Some(stemmer) => stemmer.stem(&normalized).into_owned(),
        None => normalized,
      }
    })
    .collect()
}

fn search<'a>(documents: &'a [&str], query: &str, stemmer: Option<&Stemmer>) -> Vec<&'a str> {
  let query_tokens = tokens(query, stemmer);
  if query_tokens.is_empty() {
    return Vec::new();
  }

  documents
    .iter()
    .copied()
    .filter(|document| {
      let document_tokens = tokens(document, stemmer);
      query_tokens
        .iter()
        .all(|query_token| document_tokens.contains(query_token))
    })
    .collect()
}
