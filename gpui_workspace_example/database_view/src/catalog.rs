use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use tantivy::{
  DocAddress, Index, IndexReader, Searcher, TantivyDocument, Term,
  collector::{Count, TopDocs},
  query::{
    AllQuery, BooleanQuery, BoostQuery, FuzzyTermQuery, Occur, Query, QueryParser, TermQuery,
  },
  query_grammar::{Delimiter, UserInputAst, UserInputLeaf},
  schema::{Document, FAST, INDEXED, IndexRecordOption, STORED, STRING, Schema, TEXT},
};
use tokio::task::JoinSet;

pub use crate::records::{FieldKind, FieldSpec, SearchResult};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum CollectionId {
  Books,
  Products,
  Logs,
}

impl CollectionId {
  pub const ALL: [Self; 3] = [Self::Books, Self::Products, Self::Logs];

  pub fn name(self) -> &'static str {
    match self {
      Self::Books => "图书",
      Self::Products => "商品",
      Self::Logs => "日志",
    }
  }

  pub fn path(self) -> &'static str {
    match self {
      Self::Books => "/tantivy/books",
      Self::Products => "/tantivy/products",
      Self::Logs => "/tantivy/logs",
    }
  }

  pub fn description(self) -> &'static str {
    match self {
      Self::Books => "按书名、作者、简介搜索，或使用 year:[2020 TO 2026] 查询年份。",
      Self::Products => "按商品名、描述搜索，或使用 price:[100 TO 500] 查询价格。",
      Self::Logs => "按日志内容、服务搜索，或使用 level:ERROR 筛选级别。",
    }
  }

  pub fn fields(self) -> &'static [FieldSpec] {
    use FieldKind::{Float, Keyword, Text, Unsigned};
    match self {
      Self::Books => &[
        FieldSpec {
          name: "id",
          kind: Unsigned,
        },
        FieldSpec {
          name: "title",
          kind: Text,
        },
        FieldSpec {
          name: "author",
          kind: Text,
        },
        FieldSpec {
          name: "category",
          kind: Keyword,
        },
        FieldSpec {
          name: "year",
          kind: Unsigned,
        },
        FieldSpec {
          name: "summary",
          kind: Text,
        },
      ],
      Self::Products => &[
        FieldSpec {
          name: "id",
          kind: Unsigned,
        },
        FieldSpec {
          name: "name",
          kind: Text,
        },
        FieldSpec {
          name: "category",
          kind: Keyword,
        },
        FieldSpec {
          name: "price",
          kind: Float,
        },
        FieldSpec {
          name: "stock",
          kind: Unsigned,
        },
        FieldSpec {
          name: "description",
          kind: Text,
        },
      ],
      Self::Logs => &[
        FieldSpec {
          name: "id",
          kind: Unsigned,
        },
        FieldSpec {
          name: "level",
          kind: Keyword,
        },
        FieldSpec {
          name: "service",
          kind: Keyword,
        },
        FieldSpec {
          name: "message",
          kind: Text,
        },
        FieldSpec {
          name: "timestamp",
          kind: Keyword,
        },
        FieldSpec {
          name: "duration_ms",
          kind: Unsigned,
        },
      ],
    }
  }

  fn seed_documents(self) -> Vec<Value> {
    match self {
      Self::Books => {
        let books = [
          (
            "The Rust Programming Language",
            "Steve Klabnik",
            "programming",
            "Ownership and safe systems programming",
          ),
          (
            "Tokio in Action",
            "Alice Chen",
            "programming",
            "Async Rust networking and concurrent tasks",
          ),
          (
            "Search Engine Design",
            "David Wang",
            "database",
            "Full text search and inverted indexes with Tantivy",
          ),
          (
            "Building Desktop Apps",
            "Emily Brown",
            "design",
            "Native interfaces and application architecture",
          ),
          (
            "Database Internals",
            "Alex Petrov",
            "database",
            "Storage engines and distributed systems",
          ),
          (
            "Practical Data Analysis",
            "Lin Zhang",
            "analytics",
            "Data exploration and visualization",
          ),
        ];
        (0 .. 36)
          .map(|number| {
            let (title, author, category, summary) = books[number % books.len()];
            json!({
                "id": number + 1, "title": format!("{title} / Vol. {}", number / books.len() + 1),
                "author": author, "category": category, "year": 2018 + number % 9,
                "summary": summary,
            })
          })
          .collect()
      }
      Self::Products => {
        let products = [
          (
            "Mechanical Keyboard",
            "accessories",
            "Quiet keyboard for desktop programming",
          ),
          (
            "Studio Monitor",
            "display",
            "High resolution display for design and development",
          ),
          (
            "Wireless Mouse",
            "accessories",
            "Ergonomic wireless mouse with precision tracking",
          ),
          (
            "USB Dock",
            "accessories",
            "Desktop connectivity with multiple ports",
          ),
          (
            "Portable SSD",
            "storage",
            "Fast external storage for database backups",
          ),
          (
            "Desk Light",
            "lighting",
            "Adjustable lighting for a comfortable workspace",
          ),
        ];
        (0 .. 30)
          .map(|number| {
            let (name, category, description) = products[number % products.len()];
            json!({
                "id": number + 1, "name": format!("{name} {}", number / products.len() + 1),
                "category": category, "price": 49.5 + number as f64 * 27.25,
                "stock": (number * 13) % 150, "description": description,
            })
          })
          .collect()
      }
      Self::Logs => {
        let events = [
          ("INFO", "api", "Request completed successfully"),
          ("WARN", "search", "Slow search query detected"),
          ("ERROR", "indexer", "Document indexing failed validation"),
          ("INFO", "indexer", "Index commit completed successfully"),
          ("DEBUG", "search", "Search reader reloaded after commit"),
          ("ERROR", "api", "Upstream connection timeout"),
        ];
        (0 .. 42)
          .map(|number| {
            let (level, service, message) = events[number % events.len()];
            json!({
                "id": number + 1, "level": level, "service": service, "message": message,
                "timestamp": format!("2026-12-21T10:{number:02}:00Z"),
                "duration_ms": number * 17 + 3,
            })
          })
          .collect()
      }
    }
  }
}

pub struct Collection {
  pub id: CollectionId,
  index: Index,
  reader: IndexReader,
  schema: Schema,
}

impl Collection {
  fn initialize(id: CollectionId) -> Result<Self> {
    let mut builder = Schema::builder();
    for field in id.fields() {
      match field.kind {
        FieldKind::Text => builder.add_text_field(field.name, TEXT | STORED),
        FieldKind::Keyword => builder.add_text_field(field.name, STRING | STORED),
        FieldKind::Unsigned => builder.add_u64_field(field.name, INDEXED | STORED | FAST),
        FieldKind::Float => builder.add_f64_field(field.name, INDEXED | STORED | FAST),
      };
    }
    let schema = builder.build();
    let index = Index::create_in_ram(schema.clone());
    let mut writer = index.writer::<TantivyDocument>(15_000_000)?;
    for record in id.seed_documents() {
      let document = TantivyDocument::parse_json(&schema, &record.to_string())?;
      writer.add_document(document)?;
    }
    writer
      .commit()
      .with_context(|| format!("提交{}索引失败", id.name()))?;
    writer.wait_merging_threads()?;
    let reader = index.reader()?;
    reader.reload()?;
    Ok(Self {
      id,
      index,
      reader,
      schema,
    })
  }

  pub fn count(&self) -> u64 {
    self.reader.searcher().num_docs()
  }

  pub fn schema(&self) -> &Schema {
    &self.schema
  }

  fn document(&self, searcher: &Searcher, address: DocAddress) -> Result<Map<String, Value>> {
    let document: TantivyDocument = searcher.doc(address)?;
    let stored: Map<String, Value> = serde_json::from_str(&document.to_json(&self.schema))?;
    Ok(
      stored
        .into_iter()
        .map(|(name, values)| {
          let value = values
            .as_array()
            .and_then(|values| values.first())
            .cloned()
            .unwrap_or(Value::Null);
          (name, value)
        })
        .collect(),
    )
  }

  pub fn get(&self, id: u64) -> Result<Option<Map<String, Value>>> {
    let field = self.schema.get_field("id")?;
    let query = TermQuery::new(Term::from_field_u64(field, id), IndexRecordOption::Basic);
    let searcher = self.reader.searcher();
    let hits = searcher.search(&query, &TopDocs::with_limit(1).order_by_score())?;
    hits
      .into_iter()
      .next()
      .map(|(_, address)| self.document(&searcher, address))
      .transpose()
  }

  fn expand_text_terms(&self, query: Box<dyn Query>) -> Box<dyn Query> {
    if let Some(boolean) = query.downcast_ref::<BooleanQuery>() {
      let clauses = boolean
        .clauses()
        .iter()
        .map(|(occur, query)| (*occur, self.expand_text_terms(query.box_clone())))
        .collect();
      return Box::new(BooleanQuery::with_minimum_required_clauses(
        clauses,
        boolean.get_minimum_number_should_match(),
      ));
    }
    let Some(term_query) = query.downcast_ref::<TermQuery>() else {
      return query;
    };
    let term = term_query.term();
    let field = term.field();
    let name = self.schema.get_field_entry(field).name();
    if !self
      .id
      .fields()
      .iter()
      .any(|spec| spec.name == name && matches!(spec.kind, FieldKind::Text))
    {
      return query;
    }
    let value = term.value();
    let Some(text) = value.as_str() else {
      return query;
    };
    let characters: Vec<_> = text.chars().collect();
    let mut alternatives: Vec<Box<dyn Query>> = vec![
      Box::new(BoostQuery::new(query.box_clone(), 4.0)),
      Box::new(BoostQuery::new(
        Box::new(FuzzyTermQuery::new_prefix(term.clone(), 0, false)),
        2.0,
      )),
    ];
    if characters.len() >= 3 {
      for position in 0 .. characters.len() - 1 {
        if characters[position] == characters[position + 1] {
          continue;
        }
        let mut swapped = characters.clone();
        swapped.swap(position, position + 1);
        let variant: String = swapped.into_iter().collect();
        alternatives.push(Box::new(FuzzyTermQuery::new_prefix(
          Term::from_field_text(field, &variant),
          0,
          false,
        )));
      }
    }
    if characters.len() >= 5 {
      alternatives.push(Box::new(FuzzyTermQuery::new(term.clone(), 1, true)));
    }
    Box::new(BooleanQuery::union(alternatives))
  }

  fn build_search_query(&self, parser: &QueryParser, ast: UserInputAst) -> Result<Box<dyn Query>> {
    match ast {
      UserInputAst::Clause(clauses) => {
        let clauses = clauses
          .into_iter()
          .map(|(occur, ast)| {
            Ok((
              occur.unwrap_or(Occur::Must),
              self.build_search_query(parser, ast)?,
            ))
          })
          .collect::<Result<Vec<_>>>()?;
        Ok(Box::new(BooleanQuery::new(clauses)))
      }
      UserInputAst::Boost(ast, boost) => Ok(Box::new(BoostQuery::new(
        self.build_search_query(parser, *ast)?,
        boost.into_inner() as f32,
      ))),
      UserInputAst::Leaf(leaf) => {
        let expand = matches!(leaf.as_ref(), UserInputLeaf::Literal(literal)
          if literal.delimiter == Delimiter::None && !literal.prefix);
        let query = parser.build_query_from_user_input_ast(UserInputAst::Leaf(leaf))?;
        Ok(if expand {
          self.expand_text_terms(query)
        } else {
          query
        })
      }
    }
  }

  pub fn search(&self, text: &str, offset: usize, limit: usize) -> Result<SearchResult> {
    ensure!((1 ..= 100).contains(&limit), "每页数量必须在 1 到 100 之间");
    ensure!(offset.checked_add(limit).is_some(), "分页偏移量过大");
    let default_fields = self
      .id
      .fields()
      .iter()
      .filter(|field| matches!(field.kind, FieldKind::Text | FieldKind::Keyword))
      .map(|field| self.schema.get_field(field.name))
      .collect::<tantivy::Result<Vec<_>>>()?;
    let query: Box<dyn Query> = if text.trim().is_empty() {
      Box::new(AllQuery)
    } else {
      let mut parser = QueryParser::for_index(&self.index, default_fields);
      parser.set_conjunction_by_default();
      let ast = tantivy::query_grammar::parse_query(text.trim())
        .map_err(|error| anyhow::anyhow!("查询语法错误：{error:?}"))?;
      let _ = parser
        .build_query_from_user_input_ast(ast.clone())
        .context("查询语法错误")?;
      self.build_search_query(&parser, ast)?
    };
    let searcher = self.reader.searcher();
    let (total, hits) = searcher.search(
      query.as_ref(),
      &(
        Count,
        TopDocs::with_limit(limit)
          .and_offset(offset)
          .order_by_score(),
      ),
    )?;
    let rows = hits
      .into_iter()
      .map(|(_, address)| self.document(&searcher, address))
      .collect::<Result<Vec<_>>>()?;
    Ok(SearchResult { total, rows })
  }
}

pub struct Catalog {
  collections: Vec<Collection>,
}

impl Catalog {
  pub async fn initialize() -> Result<Self> {
    let mut tasks = JoinSet::new();
    for id in CollectionId::ALL {
      tasks.spawn_blocking(move || Collection::initialize(id));
    }
    let mut collections = Vec::with_capacity(CollectionId::ALL.len());
    while let Some(result) = tasks.join_next().await {
      collections.push(result.context("初始化任务失败")??);
    }
    collections.sort_by_key(|collection| collection.id);
    Ok(Self { collections })
  }

  pub fn collections(&self) -> &[Collection] {
    &self.collections
  }

  pub fn collection(&self, id: CollectionId) -> Result<&Collection> {
    self
      .collections
      .iter()
      .find(|collection| collection.id == id)
      .with_context(|| format!("{}索引尚未初始化", id.name()))
  }
}
