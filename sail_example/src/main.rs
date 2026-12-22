use std::{
  path::{Path, PathBuf},
  time::Duration,
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use sail_example::SailClient;

mod examples;
mod output;

use output::display;

const SUMMARY_SQL: &str = "
SELECT region,
       COUNT(*) AS order_count,
       SUM(quantity) AS units,
       CAST(SUM(quantity * unit_price) AS DECIMAL(18, 2)) AS revenue
FROM orders
WHERE status = 'paid' AND quantity > 0 AND unit_price >= 0
GROUP BY region
ORDER BY revenue DESC, region";

#[derive(Parser)]
#[command(version, about = "通过 Spark Connect 调用 Sail 的 Rust 客户端")]
struct Arguments {
  #[arg(
    long,
    global = true,
    env = "SAIL_ENDPOINT",
    default_value = "http://127.0.0.1:50051"
  )]
  endpoint: String,
  #[arg(long, global = true, default_value_t = 120, value_parser = clap::value_parser!(u64).range(1..))]
  timeout_secs: u64,
  #[command(subcommand)]
  command: Action,
}

#[derive(Subcommand)]
enum Action {
  Examples {
    #[arg(value_enum, default_value = "all")]
    example: examples::Example,
    #[arg(long, default_value = "data")]
    data_dir: PathBuf,
    #[arg(long, default_value = "data/output/examples")]
    output_dir: PathBuf,
    #[arg(long)]
    overwrite: bool,
  },
  Demo {
    #[arg(long, default_value = "data/orders.csv")]
    input: PathBuf,
    #[arg(long, default_value = "data/output/region_summary")]
    output: PathBuf,
    #[arg(long)]
    overwrite: bool,
  },
  Sql {
    #[arg(
      value_name = "SQL",
      required_unless_present = "file",
      conflicts_with = "file"
    )]
    query: Option<String>,
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
  },
}

#[tokio::main]
async fn main() -> Result<()> {
  let arguments = Arguments::parse();
  if matches!(
    arguments.command,
    Action::Examples {
      example: examples::Example::List,
      ..
    }
  ) {
    examples::list();
    return Ok(());
  }
  let mut client = SailClient::connect(
    &arguments.endpoint,
    Duration::from_secs(arguments.timeout_secs),
  )
  .await?;
  let result = run(
    &mut client,
    arguments.command,
    &arguments.endpoint,
    Duration::from_secs(arguments.timeout_secs),
  )
  .await;
  let cleanup = client.close().await;
  match (result, cleanup) {
    (Err(error), cleanup) => {
      if let Err(cleanup_error) = cleanup {
        eprintln!("释放会话失败：{cleanup_error:#}");
      }
      Err(error)
    }
    (Ok(()), cleanup) => cleanup,
  }
}

async fn run(
  client: &mut SailClient,
  action: Action,
  endpoint: &str,
  timeout: Duration,
) -> Result<()> {
  match action {
    Action::Examples {
      example,
      data_dir,
      output_dir,
      overwrite,
    } => {
      let settings = examples::Settings {
        data_dir,
        output_dir: absolute_path(&output_dir)?,
        overwrite,
        endpoint: endpoint.to_owned(),
        timeout,
      };
      examples::run(client, example, &settings).await?;
    }
    Action::Sql { query, file } => {
      let query = match (query, file) {
        (Some(query), None) => query,
        (None, Some(path)) => std::fs::read_to_string(&path)
          .with_context(|| format!("读取 SQL 文件失败：{}", path.display()))?,
        _ => unreachable!("clap enforces exactly one SQL input"),
      };
      display(&client.sql(&query).await?)?;
    }
    Action::Demo {
      input,
      output,
      overwrite,
    } => {
      let input = input
        .canonicalize()
        .with_context(|| format!("输入文件不存在：{}", input.display()))?;
      let output = absolute_path(&output)?;
      ensure!(input != output, "输出路径不能与输入文件相同");
      let schema = "order_id BIGINT, region STRING, product STRING, quantity INT, unit_price \
                    DECIMAL(10, 2), status STRING";
      client
        .register_file_view("orders", "csv", path_text(&input)?, Some(schema))
        .await?;
      println!("输入 CSV：{}", input.display());
      display(
        &client
          .sql("SELECT COUNT(*) AS input_rows FROM orders")
          .await?,
      )?;
      println!("已支付订单按地区聚合：");
      display(&client.sql(SUMMARY_SQL).await?)?;
      client
        .write_parquet(SUMMARY_SQL, path_text(&output)?, overwrite)
        .await?;
      println!("Parquet 已写入：{}", output.display());
      client
        .register_file_view("saved_summary", "parquet", path_text(&output)?, None)
        .await?;
      println!("从 Parquet 回读：");
      display(
        &client
          .sql("SELECT * FROM saved_summary ORDER BY revenue DESC, region")
          .await?,
      )?;
    }
  }
  Ok(())
}

fn absolute_path(path: &Path) -> Result<PathBuf> {
  if path.is_absolute() {
    Ok(path.to_owned())
  } else {
    Ok(std::env::current_dir()?.join(path))
  }
}

fn path_text(path: &Path) -> Result<&str> {
  path.to_str().context("文件路径必须是 UTF-8")
}
