use anyhow::Result;
use sail_example::SailClient;

use super::Settings;

pub async fn run(client: &mut SailClient, settings: &Settings) -> Result<()> {
  super::file_view(
    client,
    settings,
    "dirty_orders",
    "csv",
    "dirty_orders.csv",
    "order_id STRING, region STRING, quantity STRING, unit_price STRING, status STRING",
  )
  .await?;
  client
    .sql(
      "
    CREATE OR REPLACE TEMP VIEW checked_orders AS
    WITH cleaned AS (
      SELECT TRY_CAST(order_id AS BIGINT) AS order_id,
             NULLIF(UPPER(TRIM(region)), '') AS region,
             TRY_CAST(NULLIF(TRIM(quantity), '') AS INT) AS quantity,
             TRY_CAST(NULLIF(TRIM(unit_price), '') AS DECIMAL(10,2)) AS unit_price,
             LOWER(TRIM(status)) AS status
      FROM dirty_orders
    )
    SELECT *, CASE
      WHEN order_id IS NULL THEN 'invalid_order_id'
      WHEN region IS NULL THEN 'missing_region'
      WHEN quantity IS NULL OR quantity <= 0 THEN 'invalid_quantity'
      WHEN unit_price IS NULL OR unit_price < 0 THEN 'invalid_price'
      WHEN status IS NULL OR status <> 'paid' THEN 'not_paid'
      ELSE 'valid' END AS quality_flag
    FROM cleaned
  ",
    )
    .await?;
  super::show(
    client,
    "清洗：逐行展示规范化结果与异常原因",
    "
    SELECT * FROM checked_orders ORDER BY order_id
  ",
  )
  .await?;
  super::show(
    client,
    "清洗：数据质量分布",
    "
    SELECT quality_flag, COUNT(*) AS rows
    FROM checked_orders GROUP BY quality_flag ORDER BY quality_flag
  ",
  )
  .await?;
  super::show(
    client,
    "清洗：只用有效订单计算收入",
    "
    SELECT region, CAST(SUM(quantity * unit_price) AS DECIMAL(18,2)) AS revenue
    FROM checked_orders WHERE quality_flag = 'valid'
    GROUP BY region ORDER BY revenue DESC
  ",
  )
  .await?;
  Ok(())
}
