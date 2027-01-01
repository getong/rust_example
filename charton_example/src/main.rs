mod charts;
mod cli;
mod data;
mod export;
mod gallery;

use std::{io, process::ExitCode, time::Instant};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
  match run() {
    Ok(()) => ExitCode::SUCCESS,
    Err(error) => {
      eprintln!("错误：{error}");
      ExitCode::FAILURE
    }
  }
}

fn run() -> Result<()> {
  let Some(options) = cli::Options::parse()? else {
    return Ok(());
  };
  let examples = charts::catalog();
  options.validate_selection(&examples)?;
  let selected: Vec<_> = examples
    .iter()
    .filter(|example| options.matches(example))
    .collect();
  if selected.is_empty() {
    return Err(io::Error::other("没有匹配的示例。使用 --list 查看名称和分类。").into());
  }
  if options.list {
    for example in selected {
      println!(
        "{:<24} {:<10} {}",
        example.id, example.category, example.title
      );
    }
    return Ok(());
  }
  options.validate_backend()?;
  std::fs::create_dir_all(&options.output)?;
  let started = Instant::now();
  let mut exporter = export::Exporter::new(&options);
  let mut records = Vec::with_capacity(selected.len());
  for (index, example) in selected.iter().enumerate() {
    let result = example
      .build(options.scale)
      .and_then(|figure| exporter.write(example, &figure));
    let record = result.map_err(|error| io::Error::other(format!("{}: {error}", example.id)))?;
    println!(
      "[{}/{}] {:<24} {}",
      index + 1,
      selected.len(),
      example.id,
      record.raster_backend.as_deref().unwrap_or("SVG")
    );
    records.push(record);
  }
  let tables = exporter.write_tables()?;
  exporter.write_sources()?;
  gallery::write(&options.output, &records, &tables)?;
  println!(
    "\n已生成 {} 个图表示例，耗时 {:.2}s",
    records.len(),
    started.elapsed().as_secs_f64()
  );
  println!("浏览图集：{}", options.output.join("index.html").display());
  Ok(())
}
