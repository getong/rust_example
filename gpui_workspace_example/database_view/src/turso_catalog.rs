use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use serde_json::{Map, Value};
use tokio::sync::Mutex;
use turso::{BatchStatement, Builder, Connection, Database, transaction::TransactionBehavior};

use crate::{
  kv_catalog::{KvCollectionId, KvSummary},
  records::SearchResult,
};

struct Store {
  connection: Connection,
  _database: Database,
}

pub struct TursoCatalog {
  store: Mutex<Option<Store>>,
  path: PathBuf,
  summaries: Vec<KvSummary>,
}

impl TursoCatalog {
  pub async fn open(path: impl Into<PathBuf>) -> Result<Self> {
    let path = path.into();
    if let Some(parent) = path
      .parent()
      .filter(|parent| !parent.as_os_str().is_empty())
    {
      tokio::fs::create_dir_all(parent)
        .await
        .with_context(|| format!("创建 Turso 数据目录失败：{}", parent.display()))?;
    }
    let database = Builder::new_local(path.to_str().context("Turso 路径不是有效 UTF-8")?)
      .build()
      .await
      .with_context(|| format!("打开 Turso 失败：{}", path.display()))?;
    let connection = database.connect().context("连接 Turso 失败")?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    Self::seed(&connection).await?;
    let mut summaries = Vec::new();
    for id in KvCollectionId::ALL {
      summaries.push(KvSummary {
        id,
        count: Self::scan(&connection, id, "", 0, 1).await?.total,
      });
    }
    Ok(Self {
      store: Mutex::new(Some(Store {
        connection,
        _database: database,
      })),
      path,
      summaries,
    })
  }

  async fn seed(connection: &Connection) -> Result<()> {
    let mut statements = Vec::new();
    for id in KvCollectionId::ALL {
      let table = id.prefix().trim_end_matches('/');
      statements.push(BatchStatement::new(
        format!(
          "CREATE TABLE IF NOT EXISTS {table} (record_key TEXT PRIMARY KEY, document TEXT NOT \
           NULL)"
        ),
        (),
      )?);
      for (number, document) in id.seed_documents().into_iter().enumerate() {
        statements.push(BatchStatement::new(
          format!("INSERT OR IGNORE INTO {table} (record_key, document) VALUES (?1, ?2)"),
          (
            format!("{}{:04}", id.prefix(), number + 1),
            serde_json::to_string(&document)?,
          ),
        )?);
      }
    }
    connection
      .transactional_batch(statements, TransactionBehavior::Immediate)
      .await
      .context("写入 Turso 演示数据失败")?;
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
    let store = self.store.lock().await;
    let store = store.as_ref().context("Turso 已关闭")?;
    let table = id.prefix().trim_end_matches('/');
    let mut rows = store
      .connection
      .query(
        format!("SELECT document FROM {table} WHERE record_key = ?1"),
        [key],
      )
      .await
      .context("读取 Turso 记录失败")?;
    rows
      .next()
      .await?
      .map(|row| Self::document(key.to_owned(), row.get::<String>(0)?))
      .transpose()
  }

  pub async fn search(
    &self,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    let store = self.store.lock().await;
    let store = store.as_ref().context("Turso 已关闭")?;
    Self::scan(&store.connection, id, text, offset, limit).await
  }

  async fn scan(
    connection: &Connection,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    ensure!((1 ..= 100).contains(&limit), "每页数量必须在 1 到 100 之间");
    let end_offset = offset.checked_add(limit).context("分页偏移量过大")?;
    let table = id.prefix().trim_end_matches('/');
    let mut records = connection
      .query(
        format!(
          "SELECT record_key, document FROM {table} WHERE record_key >= ?1 AND record_key < ?2 \
           ORDER BY record_key"
        ),
        (id.prefix(), format!("{table}0")),
      )
      .await
      .context("扫描 Turso 数据失败")?;
    let query = text.trim().to_lowercase();
    let mut total = 0;
    let mut rows = Vec::with_capacity(limit);
    while let Some(record) = records.next().await? {
      let row = Self::document(record.get::<String>(0)?, record.get::<String>(1)?)?;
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
      serde_json::from_str(&document).with_context(|| format!("解析 Turso 记录 {key} 失败"))?;
    row.insert("key".to_owned(), Value::String(key));
    Ok(row)
  }

  pub async fn close(&self) -> Result<()> {
    if let Some(store) = self.store.lock().await.take() {
      let result = async {
        let mut rows = store
          .connection
          .query("PRAGMA wal_checkpoint(TRUNCATE)", ())
          .await?;
        while rows.next().await?.is_some() {}
        anyhow::Ok(())
      }
      .await
      .context("同步 Turso 日志失败");
      drop(store);
      result?;
    }
    Ok(())
  }
}
