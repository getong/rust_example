use anyhow::{Context, Result, ensure};
use sail_example::SailClient;

use super::Settings;

const REPORT: &str = "
  SELECT CAST(e.ordered_at AS DATE) AS order_date, p.category,
         SUM(o.quantity) AS units,
         CAST(SUM(o.quantity * o.unit_price) AS DECIMAL(18,2)) AS revenue,
         CAST(SUM(o.quantity * (o.unit_price - p.unit_cost)) AS DECIMAL(18,2)) AS gross_profit
  FROM orders o JOIN products p ON o.product = p.product
  JOIN order_events e ON o.order_id = e.order_id
  WHERE o.status = 'paid' AND o.quantity > 0 AND o.unit_price >= 0
  GROUP BY CAST(e.ordered_at AS DATE), p.category
";

pub async fn run(client: &mut SailClient, settings: &Settings) -> Result<()> {
  super::orders(client, settings).await?;
  super::products(client, settings).await?;
  super::order_events(client, settings).await?;
  let output = settings.output_dir.join("daily_sales");
  client
    .write_parquet_partitioned(
      REPORT,
      crate::path_text(&output)?,
      &["order_date"],
      settings.overwrite,
    )
    .await?;
  println!("ETL 分区 Parquet：{}", output.display());
  client
    .register_file_view("daily_sales", "parquet", crate::path_text(&output)?, None)
    .await?;
  super::show(
    client,
    "ETL：CSV + JSON 关联后按日期分区写入并回读",
    "
    SELECT * FROM daily_sales ORDER BY order_date, category
  ",
  )
  .await?;
  let check = super::show(
    client,
    "ETL：核对写入前后的数量和收入",
    "
    SELECT
      (SELECT SUM(quantity) FROM orders WHERE status = 'paid') AS input_units,
      (SELECT SUM(units) FROM daily_sales) AS saved_units,
      (SELECT CAST(SUM(quantity * unit_price) AS DECIMAL(18,2)) FROM orders WHERE status = 'paid') \
     AS input_revenue,
      (SELECT CAST(SUM(revenue) AS DECIMAL(18,2)) FROM daily_sales) AS saved_revenue
  ",
  )
  .await?;
  let batch = check.first().context("ETL 核对未返回数据")?;
  ensure!(batch.num_rows() == 1, "ETL 核对行数异常");
  ensure!(
    batch.column(0).to_data() == batch.column(1).to_data(),
    "ETL 写入前后数量不一致"
  );
  ensure!(
    batch.column(2).to_data() == batch.column(3).to_data(),
    "ETL 写入前后收入不一致"
  );
  println!("ETL 回读核对通过");
  Ok(())
}
