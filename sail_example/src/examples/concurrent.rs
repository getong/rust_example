use anyhow::{Result, ensure};
use arrow_array::RecordBatch;
use sail_example::SailClient;

use super::Settings;

pub async fn run(settings: &Settings) -> Result<()> {
  let mut first = SailClient::connect(&settings.endpoint, settings.timeout).await?;
  let mut second = SailClient::connect(&settings.endpoint, settings.timeout).await?;
  let (first_result, second_result) =
    tokio::join!(workload(&mut first, 11), workload(&mut second, 22),);
  let (first_cleanup, second_cleanup) = tokio::join!(first.close(), second.close());
  let first_result = first_result?;
  let second_result = second_result?;
  first_cleanup?;
  second_cleanup?;
  println!("\n=== 并发：相同临时视图名，各自会话保留独立数据 ===");
  crate::output::display(&first_result)?;
  crate::output::display(&second_result)?;
  ensure!(
    !first_result.is_empty() && !second_result.is_empty(),
    "并发查询未返回结果"
  );
  ensure!(
    first_result[0].column(0).to_data() != second_result[0].column(0).to_data(),
    "会话隔离失败"
  );
  println!("两个独立会话的并发查询和隔离核对通过");
  Ok(())
}

async fn workload(client: &mut SailClient, marker: i64) -> Result<Vec<RecordBatch>> {
  client
    .sql(&format!(
      "CREATE TEMP VIEW session_marker AS SELECT CAST({marker} AS BIGINT) AS marker"
    ))
    .await?;
  client
    .sql(
      "
    SELECT marker, (SELECT COUNT(*) FROM range(1000000)) AS row_count,
           (SELECT SUM(id) FROM range(1000000)) AS id_sum
    FROM session_marker
  ",
    )
    .await
}
