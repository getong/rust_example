use std::{
  path::{Path, PathBuf},
  time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use serde_json::{Map, Value};
use sqlx::{
  QueryBuilder, Sqlite, SqlitePool,
  sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::{
  kv_catalog::{KvCollectionId, KvSummary},
  records::SearchResult,
};

pub struct SqlxCatalog {
  pool: SqlitePool,
  path: PathBuf,
  summaries: Vec<KvSummary>,
}

impl SqlxCatalog {
  pub async fn open(path: impl Into<PathBuf>) -> Result<Self> {
    let path = path.into();
    if let Some(parent) = path
      .parent()
      .filter(|parent| !parent.as_os_str().is_empty())
    {
      tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("创建 SQLx / SQLite 数据目录失败：{}", parent.display()))?;
    }
    let options = SqliteConnectOptions::new()
      .filename(&path)
      .create_if_missing(true)
      .journal_mode(SqliteJournalMode::Wal)
      .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
      .max_connections(4)
      .connect_with(options)
      .await
      .with_context(|| format!("打开 SQLx / SQLite 失败：{}", path.display()))?;
    Self::seed(&pool).await?;
    let mut summaries = Vec::new();
    for id in KvCollectionId::ALL {
      summaries.push(KvSummary {
        id,
        count: Self::scan(&pool, id, "", 0, 1).await?.total,
      });
    }
    Ok(Self {
      pool,
      path,
      summaries,
    })
  }

  async fn seed(pool: &SqlitePool) -> Result<()> {
    let mut transaction = pool.begin().await.context("开启 SQLite 初始化事务失败")?;
    for id in KvCollectionId::ALL {
      let table = id.prefix().trim_end_matches('/');
      QueryBuilder::<Sqlite>::new("CREATE TABLE IF NOT EXISTS ")
        .push(table)
        .push(" (record_key TEXT PRIMARY KEY, document TEXT NOT NULL)")
        .build()
        .execute(&mut *transaction)
        .await
        .context("创建 SQLite 数据表失败")?;
      for (number, document) in id.seed_documents().into_iter().enumerate() {
        QueryBuilder::<Sqlite>::new("INSERT INTO ")
          .push(table)
          .push(" (record_key, document) VALUES (")
          .push_bind(format!("{}{:04}", id.prefix(), number + 1))
          .push(", ")
          .push_bind(serde_json::to_string(&document)?)
          .push(") ON CONFLICT(record_key) DO NOTHING")
          .build()
          .execute(&mut *transaction)
          .await
          .context("写入 SQLite 演示数据失败")?;
      }
    }
    transaction
      .commit()
      .await
      .context("提交 SQLite 初始化事务失败")?;
    Ok(())
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  pub fn summaries(&self) -> &[KvSummary] {
    &self.summaries
  }

  pub async fn get(&self, id: KvCollectionId, key: &str) -> Result<Option<Map<String, Value>>> {
    ensure!(
      key.starts_with(id.prefix()) && key.len() > id.prefix().len(),
      "记录键不属于当前表的键空间"
    );
    let table = id.prefix().trim_end_matches('/');
    let document: Option<String> = QueryBuilder::<Sqlite>::new("SELECT document FROM ")
      .push(table)
      .push(" WHERE record_key = ")
      .push_bind(key)
      .build_query_scalar()
      .fetch_optional(&self.pool)
      .await
      .context("读取 SQLite 记录失败")?;
    document
      .map(|document| Self::document(key.to_owned(), document))
      .transpose()
  }

  pub async fn search(
    &self,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    Self::scan(&self.pool, id, text, offset, limit).await
  }

  async fn scan(
    pool: &SqlitePool,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    ensure!((1 ..= 100).contains(&limit), "每页数量必须在 1 到 100 之间");
    let end_offset = offset.checked_add(limit).context("分页偏移量过大")?;
    let table = id.prefix().trim_end_matches('/');
    let records: Vec<(String, String)> =
      QueryBuilder::<Sqlite>::new("SELECT record_key, document FROM ")
        .push(table)
        .push(" WHERE record_key >= ")
        .push_bind(id.prefix())
        .push(" AND record_key < ")
        .push_bind(format!("{table}0"))
        .push(" ORDER BY record_key")
        .build_query_as()
        .fetch_all(pool)
        .await
        .context("扫描 SQLite 数据失败")?;
    let query = text.trim().to_lowercase();
    let mut total = 0;
    let mut rows = Vec::with_capacity(limit);
    for (key, document) in records {
      let row = Self::document(key, document)?;
      let matches = query.is_empty()
        || row.values().any(|value| match value {
          Value::String(value) => value.to_lowercase().contains(&query),
          value => value.to_string().to_lowercase().contains(&query),
        });
      if matches {
        if (offset .. end_offset).contains(&total) {
          rows.push(row);
        }
        total += 1;
      }
    }
    Ok(SearchResult { total, rows })
  }

  fn document(key: String, document: String) -> Result<Map<String, Value>> {
    let mut row: Map<String, Value> =
      serde_json::from_str(&document).with_context(|| format!("解析 SQLite 记录 {key} 失败"))?;
    row.insert("key".to_owned(), Value::String(key));
    Ok(row)
  }

  pub async fn close(&self) -> Result<()> {
    self.pool.close().await;
    Ok(())
  }
}
