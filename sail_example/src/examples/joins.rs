use anyhow::Result;
use sail_example::SailClient;

use super::Settings;

pub async fn run(client: &mut SailClient, settings: &Settings) -> Result<()> {
  super::orders(client, settings).await?;
  super::products(client, settings).await?;
  super::show(
    client,
    "JOIN：订单关联商品成本，计算品类收入和毛利",
    "
    SELECT p.category, COUNT(*) AS order_count, SUM(o.quantity) AS units,
           CAST(SUM(o.quantity * o.unit_price) AS DECIMAL(18,2)) AS revenue,
           CAST(SUM(o.quantity * (o.unit_price - p.unit_cost)) AS DECIMAL(18,2)) AS gross_profit
    FROM orders o INNER JOIN products p ON o.product = p.product
    WHERE o.status = 'paid'
    GROUP BY p.category
    ORDER BY revenue DESC
  ",
  )
  .await?;
  super::show(
    client,
    "LEFT JOIN：保留没有已支付订单的商品",
    "
    SELECT p.product, p.category, COUNT(o.order_id) AS paid_orders
    FROM products p LEFT JOIN orders o
         ON p.product = o.product AND o.status = 'paid'
    GROUP BY p.product, p.category
    ORDER BY paid_orders, p.product
  ",
  )
  .await?;
  super::show(
    client,
    "ANTI JOIN：找出尚未售出的商品",
    "
    SELECT p.product FROM products p
    LEFT ANTI JOIN orders o ON p.product = o.product AND o.status = 'paid'
    ORDER BY p.product
  ",
  )
  .await?;
  Ok(())
}
