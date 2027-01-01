use charton::prelude::*;

use super::{Builder, Entry, Example, HEIGHT, WIDTH, basic, scientific, statistical, style};
use crate::{Result, data};

pub fn register(examples: &mut Vec<Example>) {
  let entries: [Entry<Composition>; 3] = [
    (
      "dashboard",
      "组合仪表盘",
      "网格布局：跨列概览和两个独立尺度的分析面板。",
      dashboard,
    ),
    (
      "marginal",
      "边际分布散点图",
      "主散点图上方和右侧附加共享尺度的直方图。",
      marginal,
    ),
    (
      "linked_panels",
      "共享横轴多面板",
      "上下两个序列面板共享时间轴。",
      linked_panels,
    ),
  ];
  examples.extend(
    entries
      .into_iter()
      .map(|(id, title, description, builder)| Example {
        id,
        title,
        description,
        category: "组合布局",
        source: "src/charts/layouts.rs",
        builder: Builder::Layout(builder),
      }),
  );
}

fn dashboard() -> Result<Composition> {
  Ok(
    Composition::grid(2, 2)
      .with_row_height(0, TrackSize::fixed(230.0))
      .with_row_height(1, TrackSize::fill(1.0))
      .with_spanning_cell(0, 0, 1, 2, style(basic::bar()?))
      .with_cell(1, 0, style(statistical::histogram()?))
      .with_cell(1, 1, style(scientific::heatmap()?))
      .with_align(Align::Each)
      .with_resolve(Resolve::Independent)
      .with_row_spacing(18.0)
      .with_column_spacing(20.0)
      .with_title("Business overview / three views")
      .with_size(WIDTH, HEIGHT),
  )
}

fn marginal() -> Result<Composition> {
  let samples = data::observations()?;
  let strip = |field: &str| -> Result<LayeredChart> {
    Ok(
      style(
        chart!(&samples)?
          .mark_hist()?
          .configure_hist(|mark| mark.with_opacity(0.55))
          .encode((
            alt::x(field).with_bins(18),
            alt::y("count"),
            alt::color("segment"),
          ))?,
      )
      .with_show_x_axis(false)
      .with_show_y_axis(false)
      .with_grid(false)
      .with_show_legend(false),
    )
  };
  Ok(
    Composition::marginal(
      style(basic::scatter()?).with_title(""),
      Marginals::new()
        .with_top(strip("feature")?)
        .with_right(strip("value")?.coord_flip())
        .with_strip_size(100.0),
    )
    .with_spacing(8.0)
    .with_legend_position(LegendPosition::Right)
    .with_title("Joint observations and marginal distributions")
    .with_size(WIDTH, HEIGHT),
  )
}

fn linked_panels() -> Result<Composition> {
  let upper = style(basic::multi_line()?)
    .with_show_x_axis(false)
    .with_show_legend(false);
  let lower = style(basic::line()?).with_title("Overall customer trend");
  Ok(
    Composition::vconcat((upper, lower))
      .with_align(Align::Each)
      .with_resolve(Resolve::Shared)
      .with_row_spacing(10.0)
      .with_title("Linked monthly panels")
      .with_size(WIDTH, HEIGHT),
  )
}
