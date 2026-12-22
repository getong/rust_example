use anyhow::Result;
use sail_example::SailClient;

use super::Settings;

pub async fn run(client: &mut SailClient, settings: &Settings) -> Result<()> {
  super::file_view(
    client,
    settings,
    "events",
    "json",
    "events.jsonl",
    "event_id STRING, user_id BIGINT, event_type STRING, attributes STRUCT<device: STRING, \
     source: STRING>, items ARRAY<STRUCT<product: STRING, quantity: INT>>",
  )
  .await?;
  super::show(
    client,
    "JSON：读取嵌套字段，按设备和来源统计购买事件",
    "
    SELECT attributes.device AS device, attributes.source AS source, COUNT(*) AS purchases
    FROM events WHERE event_type = 'purchase'
    GROUP BY attributes.device, attributes.source ORDER BY device, source
  ",
  )
  .await?;
  super::show(
    client,
    "JSON：EXPLODE 商品数组后聚合数量",
    "
    SELECT item.product AS product, SUM(item.quantity) AS units
    FROM events LATERAL VIEW EXPLODE(items) expanded AS item
    WHERE event_type = 'purchase'
    GROUP BY item.product ORDER BY units DESC, product
  ",
  )
  .await?;
  Ok(())
}
