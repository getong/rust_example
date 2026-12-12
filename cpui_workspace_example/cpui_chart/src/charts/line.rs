use cpui::{ColorStop, FillRule, GradientShape, Painter, Path, Rect, StrokeStyle};

use super::common::{self, Plot};
use crate::{data::Dataset, theme::COLORS};

pub(super) fn draw(painter: &mut Painter<'_>, data: &Dataset, pointer: Option<(f32, f32)>) {
  let count = data.current.len();
  if count < 2 {
    return;
  }
  let plot = Plot::new(painter);
  let maximum = common::nice_max(data.current.iter().chain(&data.previous).copied());
  common::grid(painter, plot, maximum, "区间营收 / 千元");
  for (values, color, filled) in [
    (&data.previous, COLORS[1], false),
    (&data.current, COLORS[0], true),
  ] {
    let points: Vec<_> = values
      .iter()
      .enumerate()
      .map(|(index, value)| {
        (
          plot.x(index as f64 / (count - 1) as f64),
          plot.y(value / maximum),
        )
      })
      .collect();
    let mut path = Path::new();
    path.move_to(points[0].0, points[0].1);
    for point in &points[1 ..] {
      path.line_to(point.0, point.1);
    }
    if filled {
      let mut area = path.clone();
      area
        .line_to(plot.x(1.0), plot.bottom())
        .line_to(plot.left, plot.bottom())
        .close();
      painter.fill_path_gradient(
        &area,
        FillRule::NonZero,
        GradientShape::Linear(180.0),
        &[
          ColorStop::new(color.alpha(0.22), 0.0),
          ColorStop::new(color.alpha(0.01), 1.0),
        ],
        Rect::new(plot.left, plot.top, plot.width, plot.height),
      );
    }
    painter.stroke_path(
      &path,
      StrokeStyle::new(if filled { 2.8 } else { 1.8 }),
      color,
    );
    for point in points {
      common::dot(painter, point, 3.2, color);
    }
  }
  for (index, label) in data.labels.iter().enumerate() {
    common::label(
      painter,
      (
        plot.x(index as f64 / (count - 1) as f64) - 10.0,
        plot.bottom() + 12.0,
      ),
      label,
    );
  }
  common::legend(painter, &[("本期", COLORS[0]), ("上期", COLORS[1])]);
  if let Some(point) = pointer.filter(|point| plot.contains(*point)) {
    let index = (((point.0 - plot.left) / plot.width) * (count - 1) as f32).round() as usize;
    let horizontal = plot.x(index as f64 / (count - 1) as f64);
    let border = painter.theme().border_strong;
    painter.line(
      (horizontal, plot.top),
      (horizontal, plot.bottom()),
      1.0,
      border,
    );
    common::tooltip(
      painter,
      point,
      &format!(
        "{} · 本期 {:.1} / 上期 {:.1} 千元",
        data.labels[index], data.current[index], data.previous[index]
      ),
    );
  }
}
