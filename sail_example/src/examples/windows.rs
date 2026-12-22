use anyhow::Result;
use sail_example::SailClient;

use super::Settings;

pub async fn run(client: &mut SailClient, settings: &Settings) -> Result<()> {
  super::orders(client, settings).await?;
  super::show(
    client,
    "窗口：每个地区收入前两名商品",
    "
    WITH sales AS (
      SELECT region, product,
             CAST(SUM(quantity * unit_price) AS DECIMAL(18,2)) AS revenue
      FROM orders WHERE status = 'paid' GROUP BY region, product
    ), ranked AS (
      SELECT *, ROW_NUMBER() OVER (PARTITION BY region ORDER BY revenue DESC, product) AS rank
      FROM sales
    )
    SELECT * FROM ranked WHERE rank <= 2 ORDER BY region, rank
  ",
  )
  .await?;
  super::show(
    client,
    "窗口：按订单顺序累计各地区收入",
    "
    SELECT order_id, region, quantity * unit_price AS order_amount,
           SUM(quantity * unit_price) OVER (
             PARTITION BY region ORDER BY order_id
             ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
           ) AS running_revenue
    FROM orders WHERE status = 'paid' ORDER BY region, order_id
  ",
  )
  .await?;
  Ok(())
}
