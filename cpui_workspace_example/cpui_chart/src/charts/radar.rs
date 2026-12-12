use std::f32::consts::{FRAC_PI_2, TAU};

use cpui::{Painter, Path, StrokeStyle};

use super::common;
use crate::{data::Dataset, theme::COLORS};

const LABELS: [&str; 6] = ["获客", "转化", "留存", "营收", "复购", "满意度"];

pub(super) fn draw(painter: &mut Painter<'_>, data: &Dataset, pointer: Option<(f32, f32)>) {
  let (width, height) = painter.size();
  let center = (width / 2.0, height / 2.0 - 14.0);
  let radius = 87.0_f32.min(width * 0.3);
  let position = |index: usize, score: f64| {
    let angle = index as f32 / 6.0 * TAU - FRAC_PI_2;
    (
      center.0 + radius * score as f32 / 100.0 * angle.cos(),
      center.1 + radius * score as f32 / 100.0 * angle.sin(),
    )
  };
  let border = painter.theme().border_strong;
  for level in [25.0, 50.0, 75.0, 100.0] {
    for index in 0 .. 6 {
      painter.line(
        position(index, level),
        position((index + 1) % 6, level),
        1.0,
        border,
      );
    }
  }
  for (index, label) in LABELS.iter().enumerate() {
    painter.line(center, position(index, 100.0), 1.0, border);
    let point = position(index, 124.0);
    let muted = painter.theme().muted_foreground;
    common::centered(painter, (point.0, point.1 - 7.0), label, 11.0, muted);
  }
  for (values, color) in [(&data.radar_previous, COLORS[1]), (&data.radar, COLORS[0])] {
    let points: Vec<_> = values
      .iter()
      .enumerate()
      .map(|(index, value)| position(index, *value))
      .collect();
    common::polygon(painter, &points, color.alpha(0.13));
    let mut path = Path::new();
    path.move_to(points[0].0, points[0].1);
    for point in &points[1 ..] {
      path.line_to(point.0, point.1);
    }
    path.close();
    painter.stroke_path(&path, StrokeStyle::new(2.0), color);
    for point in points {
      common::dot(painter, point, 3.0, color);
    }
  }
  common::legend(painter, &[("本期评分", COLORS[0]), ("上期评分", COLORS[1])]);
  if let Some(point) = pointer {
    let distance = (point.0 - center.0).hypot(point.1 - center.1);
    if distance > 12.0 && distance < radius * 1.3 {
      let angle = ((point.1 - center.1).atan2(point.0 - center.0) + FRAC_PI_2).rem_euclid(TAU);
      let index = (angle / TAU * 6.0).round() as usize % 6;
      common::tooltip(
        painter,
        point,
        &format!(
          "{} · 本期 {:.0} / 上期 {:.0} 分",
          LABELS[index], data.radar[index], data.radar_previous[index]
        ),
      );
    }
  }
}
