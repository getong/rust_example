use std::{fs, io, path::Path, time::Instant};

use serde::Serialize;

use crate::{
  Result,
  charts::{self, Example, Figure},
  cli::{Backend, Options},
  data,
};

#[derive(Serialize)]
pub struct Record {
  pub id: String,
  pub title: String,
  pub category: String,
  pub description: String,
  pub source: String,
  pub svg: String,
  pub png: Option<String>,
  pub pdf: Option<String>,
  pub raster_backend: Option<String>,
  pub width: u32,
  pub height: u32,
  pub scale: f32,
  pub export_ms: u128,
}

#[derive(Serialize)]
pub struct Table {
  pub id: String,
  pub title: String,
  pub csv: String,
  pub columns: Vec<String>,
  pub rows: Vec<Vec<String>>,
  pub total_rows: usize,
}

pub struct Exporter<'options> {
  options: &'options Options,
  #[cfg(feature = "wgpu")]
  gpu: Option<charton::render::WgpuRenderer>,
}

impl<'options> Exporter<'options> {
  pub fn new(options: &'options Options) -> Self {
    Self {
      options,
      #[cfg(feature = "wgpu")]
      gpu: None,
    }
  }

  pub fn write(&mut self, example: &Example, figure: &Figure) -> Result<Record> {
    let started = Instant::now();
    let svg_name = format!("{}.svg", example.id);
    let svg = match figure {
      Figure::Plot(chart) => chart.to_svg()?,
      Figure::Layout(layout) => layout.to_svg()?,
    };
    fs::write(self.options.output.join(&svg_name), svg)?;
    let mut record = Record {
      id: example.id.to_owned(),
      title: example.title.to_owned(),
      category: example.category.to_owned(),
      description: example.description.to_owned(),
      source: example.source.to_owned(),
      svg: svg_name,
      png: None,
      pdf: None,
      raster_backend: None,
      width: charts::WIDTH,
      height: charts::HEIGHT,
      scale: self.options.scale,
      export_ms: 0,
    };
    if self.options.png {
      let (bytes, backend) = self.png(figure)?;
      let filename = format!("{}.png", example.id);
      fs::write(self.options.output.join(&filename), bytes)?;
      record.png = Some(filename);
      record.raster_backend = Some(backend.to_owned());
    }
    if self.options.pdf {
      let bytes = match figure {
        Figure::Plot(chart) => chart.to_pdf()?,
        Figure::Layout(layout) => layout.to_pdf()?,
      };
      let filename = format!("{}.pdf", example.id);
      fs::write(self.options.output.join(&filename), bytes)?;
      record.pdf = Some(filename);
    }
    record.export_ms = started.elapsed().as_millis();
    Ok(record)
  }

  fn png(&mut self, figure: &Figure) -> Result<(Vec<u8>, &'static str)> {
    if self.options.backend == Backend::Wgpu {
      #[cfg(feature = "wgpu")]
      if let Figure::Plot(chart) = figure {
        if self.gpu.is_none() {
          self.gpu = Some(
            std::panic::catch_unwind(charton::render::WgpuRenderer::new).map_err(|_| {
              io::Error::other("wgpu 初始化失败，请确认设备支持图形 API，或使用 --backend cpu")
            })?,
          );
        }
        let renderer = self
          .gpu
          .as_mut()
          .ok_or_else(|| io::Error::other("wgpu renderer 未初始化"))?;
        let pixels = renderer.render(
          chart.as_ref(),
          charts::WIDTH,
          charts::HEIGHT,
          self.options.scale,
        )?;
        let width = (charts::WIDTH as f32 * self.options.scale).round() as u32;
        let height = (charts::HEIGHT as f32 * self.options.scale).round() as u32;
        let pixmap = tiny_skia::Pixmap::from_vec(
          pixels,
          tiny_skia::IntSize::from_wh(width, height)
            .ok_or_else(|| io::Error::other("无效的 PNG 尺寸"))?,
        )
        .ok_or_else(|| io::Error::other("wgpu 返回的像素长度不正确"))?;
        return Ok((pixmap.encode_png()?, "wgpu"));
      }
    }
    let bytes = match figure {
      Figure::Plot(chart) => chart.to_png()?,
      Figure::Layout(layout) => layout.to_png()?,
    };
    Ok((bytes, "cpu"))
  }

  pub fn write_tables(&self) -> Result<Vec<Table>> {
    let directory = self.options.output.join("data");
    fs::create_dir_all(&directory)?;
    let datasets = [
      ("sales", "产品与区域销售", data::sales()?),
      ("series", "36 个月的业务序列", data::series()?),
      ("observations", "三类样本与两个队列", data::observations()?),
      ("heatmap", "每周活动热力数据", data::heatmap()?),
      ("scalar_field", "等高线标量场", data::scalar_field()?),
    ];
    let mut tables = Vec::new();
    for (id, title, dataset) in datasets {
      let mut columns = dataset.get_column_names();
      columns.sort();
      let rows: Vec<Vec<String>> = (0 .. dataset.height())
        .map(|row| {
          columns
            .iter()
            .map(|column| dataset.get(column, row).to_string().unwrap_or_default())
            .collect()
        })
        .collect();
      let mut csv = String::from("\u{feff}");
      for row in std::iter::once(&columns).chain(&rows) {
        let escaped: Vec<_> = row
          .iter()
          .map(|cell| format!("\"{}\"", cell.replace('"', "\"\"")))
          .collect();
        csv.push_str(&escaped.join(","));
        csv.push('\n');
      }
      let filename = format!("data/{id}.csv");
      fs::write(self.options.output.join(&filename), csv)?;
      tables.push(Table {
        id: id.to_owned(),
        title: title.to_owned(),
        csv: filename,
        columns,
        rows: rows.into_iter().take(12).collect(),
        total_rows: dataset.height(),
      });
    }
    Ok(tables)
  }

  pub fn write_sources(&self) -> Result<()> {
    let sources = [
      ("src/charts/basic.rs", include_str!("charts/basic.rs")),
      (
        "src/charts/statistical.rs",
        include_str!("charts/statistical.rs"),
      ),
      (
        "src/charts/scientific.rs",
        include_str!("charts/scientific.rs"),
      ),
      ("src/charts/recipes.rs", include_str!("charts/recipes.rs")),
      ("src/charts/layouts.rs", include_str!("charts/layouts.rs")),
      ("src/charts/mod.rs", include_str!("charts/mod.rs")),
      ("src/data.rs", include_str!("data.rs")),
    ];
    for (filename, contents) in sources {
      let path = self.options.output.join(filename);
      fs::create_dir_all(
        path
          .parent()
          .ok_or_else(|| io::Error::other("源文件路径缺少父目录"))?,
      )?;
      fs::write(path, contents)?;
    }
    Ok(())
  }
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
  fs::write(path, serde_json::to_vec_pretty(value)?)?;
  Ok(())
}
