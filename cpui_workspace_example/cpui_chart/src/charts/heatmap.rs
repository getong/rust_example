use cpui::{Painter, Rect};

use super::common;
use crate::{data::Dataset, theme::COLORS};

pub(super) fn draw(painter: &mut Painter<'_>, data: &Dataset, pointer: Option<(f32, f32)>) {
  let (width, height) = painter.size();
  let left = 38.0;
  let top = 28.0;
  let step = (width - left - 8.0) / 12.0;
  let row_height = 26.0;
  let background = painter.theme().muted;
  let accent = COLORS[0];
  let mut hovered = None;
  for (day, name) in ["一", "二", "三", "四", "五", "六", "日"]
    .iter()
    .enumerate()
  {
    common::label(painter, (4.0, top + day as f32 * row_height + 5.0), name);
    for (hour, &value) in data.activity[day].iter().enumerate() {
      let horizontal = left + hour as f32 * step;
      let vertical = top + day as f32 * row_height;
      let cell = Rect::new(horizontal, vertical, step - 4.0, row_height - 4.0);
      painter.rounded(cell, 4.0, background);
      painter.rounded(cell, 4.0, accent.alpha((0.08 + value * 0.92) as f32));
      if pointer.is_some_and(|point| {
        point.0 >= horizontal
          && point.0 <= horizontal + cell.w
          && point.1 >= vertical
          && point.1 <= vertical + cell.h
      }) {
        hovered = Some((day, hour, value));
      }
    }
  }
  for hour in (0 .. 12).step_by(2) {
    common::label(
      painter,
      (left + hour as f32 * step, 6.0),
      format_args!("{:02}:00", hour * 2),
    );
  }
  common::label(painter, (left, height - 19.0), "相对活跃度");
  let legend_left = width - 154.0;
  common::label(painter, (legend_left - 20.0, height - 19.0), "低");
  for index in 0 .. 5 {
    painter.rounded(
      Rect::new(legend_left + index as f32 * 23.0, height - 20.0, 18.0, 14.0),
      3.0,
      accent.alpha(0.12 + index as f32 * 0.22),
    );
  }
  common::label(painter, (width - 24.0, height - 19.0), "高");
  if let (Some((day, hour, value)), Some(point)) = (hovered, pointer) {
    common::tooltip(
      painter,
      point,
      &format!(
        "周{} · {:02}:00–{:02}:00 · 活跃度 {:.0}%",
        ["一", "二", "三", "四", "五", "六", "日"][day],
        hour * 2,
        hour * 2 + 2,
        value * 100.0
      ),
    );
  }
}
