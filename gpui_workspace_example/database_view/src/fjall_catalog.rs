use std::{
  path::{Path, PathBuf},
  sync::RwLock,
};

use anyhow::{Context, Result, ensure};
use fjall::{Database, KeyspaceCreateOptions, PersistMode, Readable};
use serde_json::{Map, Value};

use crate::{
  kv_catalog::{KvCollectionId, KvSummary},
  records::SearchResult,
};

pub struct FjallCatalog {
  database: RwLock<Option<Database>>,
  path: PathBuf,
  summaries: Vec<KvSummary>,
}

impl FjallCatalog {
  pub fn open(path: PathBuf) -> Result<Self> {
    let database = Database::builder(&path)
      .open()
      .with_context(|| format!("打开 Fjall 失败：{}", path.display()))?;
    Self::seed(&database)?;
    let summaries = KvCollectionId::ALL
      .into_iter()
      .map(|id| {
        Ok(KvSummary {
          id,
          count: Self::scan(&database, id, "", 0, 1)?.total,
        })
      })
      .collect::<Result<Vec<_>>>()?;
    Ok(Self {
      database: RwLock::new(Some(database)),
      path,
      summaries,
    })
  }

  fn seed(database: &Database) -> Result<()> {
    let mut batch = database.batch().durability(Some(PersistMode::SyncAll));
    for id in KvCollectionId::ALL {
      let keyspace = database
        .keyspace(
          id.prefix().trim_end_matches('/'),
          KeyspaceCreateOptions::default,
        )
        .context("打开 Fjall 键空间失败")?;
      for (number, document) in id.seed_documents().into_iter().enumerate() {
        let key = format!("{}{:04}", id.prefix(), number + 1);
        if keyspace.get(key.as_bytes())?.is_none() {
          batch.insert(&keyspace, key.as_bytes(), serde_json::to_vec(&document)?);
        }
      }
    }
    batch.commit().context("写入 Fjall 演示数据失败")
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  pub fn summaries(&self) -> &[KvSummary] {
    &self.summaries
  }

  pub fn get(&self, id: KvCollectionId, key: &str) -> Result<Option<Map<String, Value>>> {
    ensure!(
      key.starts_with(id.prefix()) && key.len() > id.prefix().len(),
      "记录键不属于当前键空间"
    );
    let database = self
      .database
      .read()
      .map_err(|error| anyhow::anyhow!("读取 Fjall 存储锁失败：{error}"))?;
    let database = database.as_ref().context("Fjall 已关闭")?;
    let keyspace = database
      .keyspace(
        id.prefix().trim_end_matches('/'),
        KeyspaceCreateOptions::default,
      )
      .context("打开 Fjall 键空间失败")?;
    keyspace
      .get(key.as_bytes())?
      .map(|value| {
        let mut row: Map<String, Value> =
          serde_json::from_slice(&value).with_context(|| format!("解析 Fjall 记录 {key} 失败"))?;
        row.insert("key".to_owned(), Value::String(key.to_owned()));
        Ok(row)
      })
      .transpose()
  }

  pub fn search(
    &self,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    let database = self
      .database
      .read()
      .map_err(|error| anyhow::anyhow!("读取 Fjall 存储锁失败：{error}"))?;
    let database = database.as_ref().context("Fjall 已关闭")?;
    Self::scan(database, id, text, offset, limit)
  }

  fn scan(
    database: &Database,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    ensure!((1 ..= 100).contains(&limit), "每页数量必须在 1 到 100 之间");
    let end_offset = offset.checked_add(limit).context("分页范围溢出")?;
    let keyspace = database
      .keyspace(
        id.prefix().trim_end_matches('/'),
        KeyspaceCreateOptions::default,
      )
      .context("打开 Fjall 键空间失败")?;
    let snapshot = database.snapshot();
    let query = text.trim().to_lowercase();
    let mut total = 0;
    let mut rows = Vec::with_capacity(limit);
    for entry in snapshot.prefix(&keyspace, id.prefix()) {
      let (key, value) = entry.into_inner().context("扫描 Fjall 数据失败")?;
      let key = String::from_utf8(key.to_vec()).context("Fjall 键不是有效 UTF-8")?;
      let mut row: Map<String, Value> =
        serde_json::from_slice(&value).with_context(|| format!("解析 Fjall 记录 {key} 失败"))?;
      row.insert("key".to_owned(), Value::String(key));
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

  pub fn close(&self) -> Result<()> {
    let database = self
      .database
      .write()
      .map_err(|error| anyhow::anyhow!("关闭 Fjall 存储锁失败：{error}"))?
      .take();
    if let Some(database) = database {
      let result = database
        .persist(PersistMode::SyncAll)
        .context("同步 Fjall 日志失败");
      drop(database);
      result?;
    }
    Ok(())
  }
}
