use std::sync::Arc;

use anyhow::{Context, Result};
use arrow_array::{Array, ArrayRef, Float64Array, Int64Array, RecordBatch, StringArray};
use sail_example::SailClient;

pub async fn run(client: &mut SailClient) -> Result<()> {
  let first = sensor_batch(
    vec!["sensor-a", "sensor-a", "sensor-b", "sensor-b", "sensor-c"],
    vec![Some(20.0), Some(22.0), Some(30.0), None, Some(25.0)],
  )?;
  let second = sensor_batch(
    vec!["sensor-a", "sensor-b", "sensor-c"],
    vec![Some(24.0), Some(32.0), Some(27.0)],
  )?;
  client
    .register_arrow_view("sensor_readings", &[first, second])
    .await?;
  let batches = super::show(
    client,
    "Arrow：上传两个 Rust 内存批次，由 Sail 聚合",
    "
    SELECT device, COUNT(*) AS sample_count, COUNT(temperature) AS valid_count,
           CAST(AVG(temperature) AS DOUBLE) AS average_temperature
    FROM sensor_readings GROUP BY device ORDER BY device
  ",
  )
  .await?;
  println!("通过 Arrow 强类型数组读取结果：");
  for batch in &batches {
    let devices = batch
      .column(0)
      .as_any()
      .downcast_ref::<StringArray>()
      .context("device 列不是 StringArray")?;
    let samples = batch
      .column(1)
      .as_any()
      .downcast_ref::<Int64Array>()
      .context("sample_count 列不是 Int64Array")?;
    let averages = batch
      .column(3)
      .as_any()
      .downcast_ref::<Float64Array>()
      .context("average_temperature 列不是 Float64Array")?;
    for row in 0 .. batch.num_rows() {
      let average = (!averages.is_null(row)).then(|| averages.value(row));
      println!(
        "device={} samples={} average={average:?}",
        devices.value(row),
        samples.value(row)
      );
    }
  }
  Ok(())
}

fn sensor_batch(devices: Vec<&str>, temperatures: Vec<Option<f64>>) -> Result<RecordBatch> {
  Ok(RecordBatch::try_from_iter_with_nullable([
    (
      "device",
      Arc::new(StringArray::from(devices)) as ArrayRef,
      false,
    ),
    (
      "temperature",
      Arc::new(Float64Array::from(temperatures)) as ArrayRef,
      true,
    ),
  ])?)
}
