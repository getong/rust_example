use std::{
  path::{Path, PathBuf},
  sync::RwLock,
};

use anyhow::{Context, Result, ensure};
use rocksdb::{DB, Direction, IteratorMode, Options, ReadOptions, WriteBatch, WriteOptions};
use serde_json::{Map, Value};

use crate::{
  kv_catalog::{KvCollectionId, KvSummary},
  records::SearchResult,
};

pub struct RocksCatalog {
  database: RwLock<Option<DB>>,
  path: PathBuf,
  summaries: Vec<KvSummary>,
}

impl RocksCatalog {
  pub fn open(path: PathBuf) -> Result<Self> {
    let mut options = Options::default();
    options.create_if_missing(true);
    options.create_missing_column_families(true);
    let mut families = if path.join("CURRENT").exists() {
      DB::list_cf(&options, &path).context("读取 RocksDB 列族失败")?
    } else {
      Vec::new()
    };
    for id in KvCollectionId::ALL {
      let name = id.prefix().trim_end_matches('/');
      if !families.iter().any(|family| family == name) {
        families.push(name.to_owned());
      }
    }
    let database = DB::open_cf(&options, &path, families)
      .with_context(|| format!("打开 RocksDB 失败：{}", path.display()))?;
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

  fn seed(database: &DB) -> Result<()> {
    let mut batch = WriteBatch::default();
    for id in KvCollectionId::ALL {
      let family = database
        .cf_handle(id.prefix().trim_end_matches('/'))
        .context("RocksDB 列族不存在")?;
      for (number, document) in id.seed_documents().into_iter().enumerate() {
        let key = format!("{}{:04}", id.prefix(), number + 1);
        if database.get_cf(family, key.as_bytes())?.is_none() {
          batch.put_cf(family, key.as_bytes(), serde_json::to_vec(&document)?);
        }
      }
    }
    let mut options = WriteOptions::default();
    options.set_sync(true);
    database
      .write_opt(batch, &options)
      .context("写入 RocksDB 演示数据失败")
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
      "记录键不属于当前列族的键空间"
    );
    let database = self
      .database
      .read()
      .map_err(|error| anyhow::anyhow!("读取 RocksDB 存储锁失败：{error}"))?;
    let database = database.as_ref().context("RocksDB 已关闭")?;
    let family = database
      .cf_handle(id.prefix().trim_end_matches('/'))
      .context("RocksDB 列族不存在")?;
    database
      .get_cf(family, key.as_bytes())?
      .map(|value| {
        let mut row: Map<String, Value> = serde_json::from_slice(&value)
          .with_context(|| format!("解析 RocksDB 记录 {key} 失败"))?;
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
      .map_err(|error| anyhow::anyhow!("读取 RocksDB 存储锁失败：{error}"))?;
    let database = database.as_ref().context("RocksDB 已关闭")?;
    Self::scan(database, id, text, offset, limit)
  }

  fn scan(
    database: &DB,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    ensure!((1 ..= 100).contains(&limit), "每页数量必须在 1 到 100 之间");
    let end_offset = offset.checked_add(limit).context("分页偏移量过大")?;
    let family = database
      .cf_handle(id.prefix().trim_end_matches('/'))
      .context("RocksDB 列族不存在")?;
    let mut options = ReadOptions::default();
    options.set_iterate_lower_bound(id.prefix().as_bytes().to_vec());
    options.set_iterate_upper_bound(format!("{}0", id.prefix().trim_end_matches('/')).into_bytes());
    let snapshot = database.snapshot();
    let query = text.trim().to_lowercase();
    let mut total = 0;
    let mut rows = Vec::with_capacity(limit);
    for entry in snapshot.iterator_cf_opt(
      family,
      options,
      IteratorMode::From(id.prefix().as_bytes(), Direction::Forward),
    ) {
      let (key, value) = entry.context("扫描 RocksDB 数据失败")?;
      let key = String::from_utf8(key.to_vec()).context("RocksDB 键不是有效 UTF-8")?;
      let mut row: Map<String, Value> =
        serde_json::from_slice(&value).with_context(|| format!("解析 RocksDB 记录 {key} 失败"))?;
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
      .map_err(|error| anyhow::anyhow!("关闭 RocksDB 存储锁失败：{error}"))?
      .take();
    if let Some(database) = database {
      let result = database.flush_wal(true).context("同步 RocksDB 日志失败");
      drop(database);
      result?;
    }
    Ok(())
  }
}
