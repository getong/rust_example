use anyhow::Result;
use arrow_array::RecordBatch;
use arrow_cast::pretty::pretty_format_batches;

pub fn display(batches: &[RecordBatch]) -> Result<()> {
  let rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
  if batches.iter().any(|batch| batch.num_columns() > 0) {
    println!("{}", pretty_format_batches(batches)?);
  }
  println!("({rows} rows)\n");
  Ok(())
}
