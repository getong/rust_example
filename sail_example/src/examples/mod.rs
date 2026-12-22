use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use arrow_array::RecordBatch;
use clap::ValueEnum;
use sail_example::SailClient;

mod arrow;
mod basics;
mod concurrent;
mod etl;
mod joins;
mod json;
mod quality;
mod timeseries;
mod windows;

#[derive(Clone, Copy, ValueEnum)]
pub enum Example {
  List,
  All,
  Basics,
  Joins,
  Windows,
  Timeseries,
  Json,
  Quality,
  Arrow,
  Etl,
  Concurrent,
}

const CATALOG: [(Example, &str, &str); 9] = [
  (
    Example::Basics,
    "basics",
    "range、表达式、过滤、NULL 和 CASE",
  ),
  (Example::Joins, "joins", "CSV 维表 JOIN、利润汇总、未售商品"),
  (Example::Windows, "windows", "地区商品排名、订单累计收入"),
  (
    Example::Timeseries,
    "timeseries",
    "JSON 订单时间、每日收入、移动平均、LAG",
  ),
  (Example::Json, "json", "嵌套 JSON、结构体字段、EXPLODE 数组"),
  (
    Example::Quality,
    "quality",
    "脏 CSV、TRY_CAST、清洗、异常原因分类",
  ),
  (
    Example::Arrow,
    "arrow",
    "Rust 构造 Arrow 批次、上传、强类型读取",
  ),
  (Example::Etl, "etl", "多源 ETL、日期分区 Parquet、回读核对"),
  (
    Example::Concurrent,
    "concurrent",
    "两个独立会话并发查询和隔离验证",
  ),
];

pub struct Settings {
  pub data_dir: PathBuf,
  pub output_dir: PathBuf,
  pub overwrite: bool,
  pub endpoint: String,
  pub timeout: Duration,
}

pub fn list() {
  for (_, name, description) in CATALOG {
    println!("{name:12} {description}");
  }
  println!("all          按顺序运行所有示例");
}

pub async fn run(client: &mut SailClient, example: Example, settings: &Settings) -> Result<()> {
  let selected = match example {
    Example::All => CATALOG.iter().map(|(example, _, _)| *example).collect(),
    Example::List => {
      list();
      return Ok(());
    }
    example => vec![example],
  };
  for example in selected {
    match example {
      Example::Basics => basics::run(client).await?,
      Example::Joins => joins::run(client, settings).await?,
      Example::Windows => windows::run(client, settings).await?,
      Example::Timeseries => timeseries::run(client, settings).await?,
      Example::Json => json::run(client, settings).await?,
      Example::Quality => quality::run(client, settings).await?,
      Example::Arrow => arrow::run(client).await?,
      Example::Etl => etl::run(client, settings).await?,
      Example::Concurrent => concurrent::run(settings).await?,
      Example::All | Example::List => unreachable!(),
    }
  }
  Ok(())
}

async fn file_view(
  client: &mut SailClient,
  settings: &Settings,
  name: &str,
  format: &str,
  file: &str,
  schema: &str,
) -> Result<()> {
  let path = settings
    .data_dir
    .join(file)
    .canonicalize()
    .with_context(|| format!("找不到示例数据：{}", settings.data_dir.join(file).display()))?;
  client
    .register_file_view(name, format, crate::path_text(&path)?, Some(schema))
    .await
}

async fn orders(client: &mut SailClient, settings: &Settings) -> Result<()> {
  file_view(
    client,
    settings,
    "orders",
    "csv",
    "orders.csv",
    "order_id BIGINT, region STRING, product STRING, quantity INT, unit_price DECIMAL(10,2), \
     status STRING",
  )
  .await
}

async fn products(client: &mut SailClient, settings: &Settings) -> Result<()> {
  file_view(
    client,
    settings,
    "products",
    "csv",
    "products.csv",
    "product STRING, category STRING, unit_cost DECIMAL(10,2)",
  )
  .await
}

async fn order_events(client: &mut SailClient, settings: &Settings) -> Result<()> {
  file_view(
    client,
    settings,
    "order_events",
    "json",
    "order_events.jsonl",
    "order_id BIGINT, customer_id BIGINT, ordered_at STRING",
  )
  .await
}

async fn show(client: &mut SailClient, title: &str, query: &str) -> Result<Vec<RecordBatch>> {
  println!("\n=== {title} ===");
  let batches = client
    .sql(query)
    .await
    .with_context(|| format!("示例失败：{title}"))?;
  crate::output::display(&batches)?;
  Ok(batches)
}
