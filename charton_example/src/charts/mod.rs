mod basic;
mod layouts;
mod recipes;
mod scientific;
mod statistical;

use charton::prelude::*;

use crate::Result;

pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 600;

type Entry<Output> = (
  &'static str,
  &'static str,
  &'static str,
  fn() -> Result<Output>,
);

pub enum Figure {
  Plot(Box<LayeredChart>),
  Layout(Box<Composition>),
}

pub enum Builder {
  Plot(fn() -> Result<LayeredChart>),
  Layout(fn() -> Result<Composition>),
}

pub struct Example {
  pub id: &'static str,
  pub title: &'static str,
  pub category: &'static str,
  pub description: &'static str,
  pub source: &'static str,
  builder: Builder,
}

impl Example {
  fn plot(
    id: &'static str,
    title: &'static str,
    category: &'static str,
    description: &'static str,
    source: &'static str,
    builder: fn() -> Result<LayeredChart>,
  ) -> Self {
    Self {
      id,
      title,
      category,
      description,
      source,
      builder: Builder::Plot(builder),
    }
  }

  pub fn build(&self, scale: f32) -> Result<Figure> {
    match self.builder {
      Builder::Plot(builder) => Ok(Figure::Plot(Box::new(
        style(builder()?)
          .with_description(self.description)
          .with_scale_factor(scale),
      ))),
      Builder::Layout(builder) => Ok(Figure::Layout(Box::new(
        builder()?.with_scale_factor(scale),
      ))),
    }
  }
}

pub fn style(chart: impl Into<LayeredChart>) -> LayeredChart {
  chart
    .into()
    .with_size(WIDTH, HEIGHT)
    .configure_theme(|theme| {
      theme
        .with_background_color("#ffffff")
        .with_grid_color("#e8edf3")
        .with_palette(ColorPalette::from(vec![
          "#2563eb", "#0d9488", "#f59e0b", "#e11d48", "#8b5cf6", "#64748b",
        ]))
        .with_title_color("#162b44")
        .with_title_size(23.0)
        .with_label_color("#334155")
        .with_tick_label_color("#64748b")
    })
}

pub fn catalog() -> Vec<Example> {
  let mut examples = Vec::new();
  basic::register(&mut examples);
  statistical::register(&mut examples);
  scientific::register(&mut examples);
  recipes::register(&mut examples);
  layouts::register(&mut examples);
  examples
}
