use anyhow::Result;
use sail_example::SailClient;

use super::Settings;

pub async fn run(client: &mut SailClient, settings: &Settings) -> Result<()> {
  super::orders(client, settings).await?;
  super::order_events(client, settings).await?;
  client
    .sql(
      "
    CREATE OR REPLACE TEMP VIEW dated_orders AS
    SELECT o.*, e.customer_id, CAST(e.ordered_at AS TIMESTAMP) AS ordered_at
    FROM orders o JOIN order_events e ON o.order_id = e.order_id
    WHERE o.status = 'paid'
  ",
    )
    .await?;
  super::show(
    client,
    "时间统计：每日收入和三日移动平均",
    "
    WITH daily AS (
      SELECT CAST(ordered_at AS DATE) AS order_date, COUNT(*) AS orders,
             CAST(SUM(quantity * unit_price) AS DECIMAL(18,2)) AS revenue
      FROM dated_orders GROUP BY CAST(ordered_at AS DATE)
    )
    SELECT *, CAST(AVG(revenue) OVER (
      ORDER BY order_date ROWS BETWEEN 2 PRECEDING AND CURRENT ROW
    ) AS DECIMAL(18,2)) AS moving_average
    FROM daily ORDER BY order_date
  ",
  )
  .await?;
  super::show(
    client,
    "时间统计：LAG 查看客户上一次购买时间",
    "
    SELECT customer_id, order_id, ordered_at,
           LAG(ordered_at) OVER (PARTITION BY customer_id ORDER BY ordered_at, order_id) AS \
     previous_order
    FROM dated_orders ORDER BY customer_id, ordered_at, order_id
  ",
  )
  .await?;
  Ok(())
}
