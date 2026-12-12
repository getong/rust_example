use cpui::{Painter, Rect};

use super::common::{self, Plot};
use crate::{data::Dataset, theme::COLORS};

pub(super) fn draw(painter: &mut Painter<'_>, data: &Dataset, pointer: Option<(f32, f32)>) {
  if data.current.is_empty() {
    return;
  }
  let plot = Plot::new(painter);
  let maximum = common::nice_max(data.current.iter().chain(&data.previous).copied());
  common::grid(painter, plot, maximum, "区间营收 / 千元");
  let step = plot.width / data.current.len() as f32;
  let bar_width = (step * 0.28).min(24.0);
  for (index, (current, previous)) in data.current.iter().zip(&data.previous).enumerate() {
    let center = plot.left + step * (index as f32 + 0.5);
    for (offset, value, color) in [
      (-bar_width - 2.0, *current, COLORS[0]),
      (2.0, *previous, COLORS[1]),
    ] {
      let vertical = plot.y(value / maximum);
      painter.rounded(
        Rect::new(
          center + offset,
          vertical,
          bar_width,
          plot.bottom() - vertical,
        ),
        [3.0, 3.0, 0.0, 0.0],
        color,
      );
    }
    common::label(
      painter,
      (center - 10.0, plot.bottom() + 12.0),
      &data.labels[index],
    );
  }
  common::legend(painter, &[("本期", COLORS[0]), ("上期", COLORS[1])]);
  if let Some(point) = pointer.filter(|point| plot.contains(*point)) {
    let index = (((point.0 - plot.left) / step) as usize).min(data.current.len() - 1);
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
