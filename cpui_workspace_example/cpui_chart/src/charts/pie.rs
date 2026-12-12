use std::f32::consts::{FRAC_PI_2, TAU};

use cpui::{Font, Painter};

use super::common;
use crate::data::Slice;

pub(super) fn draw(
  painter: &mut Painter<'_>,
  slices: &[Slice],
  donut: bool,
  pointer: Option<(f32, f32)>,
) {
  let total: f64 = slices.iter().map(|slice| slice.value.max(0.0)).sum();
  if total <= 0.0 {
    common::label(painter, (24.0, 90.0), "暂无数据");
    return;
  }
  let (width, height) = painter.size();
  let center = (width * 0.28, height * 0.48);
  let radius = (width * 0.24).min(100.0);
  let inner = if donut { radius * 0.68 } else { 0.0 };
  let mut start = -FRAC_PI_2;
  let mut hovered = None;
  for (index, slice) in slices.iter().enumerate() {
    let angle = (slice.value.max(0.0) / total) as f32 * TAU;
    let end = start + angle;
    let active = pointer.is_some_and(|point| {
      let horizontal = point.0 - center.0;
      let vertical = point.1 - center.1;
      let distance = horizontal.hypot(vertical);
      let direction = (vertical.atan2(horizontal) + FRAC_PI_2).rem_euclid(TAU) - FRAC_PI_2;
      distance >= inner && distance <= radius && direction >= start && direction < end
    });
    let steps = (angle * radius / 3.0).ceil().max(2.0) as usize;
    let outer_radius = radius + if active { 4.0 } else { 0.0 };
    let mut points = Vec::with_capacity((steps + 1) * 2);
    for step in 0 ..= steps {
      let direction = start + angle * step as f32 / steps as f32;
      points.push((
        center.0 + outer_radius * direction.cos(),
        center.1 + outer_radius * direction.sin(),
      ));
    }
    if donut {
      for step in (0 ..= steps).rev() {
        let direction = start + angle * step as f32 / steps as f32;
        points.push((
          center.0 + inner * direction.cos(),
          center.1 + inner * direction.sin(),
        ));
      }
    } else {
      points.push(center);
    }
    common::polygon(painter, &points, slice.color);
    if !donut && angle > 0.35 {
      let middle = start + angle / 2.0;
      common::centered(
        painter,
        (
          center.0 + radius * 0.7 * middle.cos(),
          center.1 + radius * 0.7 * middle.sin() - 7.0,
        ),
        &format!("{:.0}%", slice.value / total * 100.0),
        12.0,
        cpui::Color::hex(0xffffff),
      );
    }
    if active {
      hovered = Some(index);
    }
    start = end;
  }
  if donut {
    let foreground = painter.theme().foreground;
    let muted = painter.theme().muted_foreground;
    common::centered(
      painter,
      (center.0, center.1 - 20.0),
      &format!("{:.1}k", total / 1000.0),
      26.0,
      foreground,
    );
    common::centered(
      painter,
      (center.0, center.1 + 15.0),
      "总访问量",
      11.0,
      muted,
    );
  }
  let legend_left = width * 0.57;
  let legend_top = (height - slices.len() as f32 * 36.0) / 2.0;
  for (index, slice) in slices.iter().enumerate() {
    let vertical = legend_top + index as f32 * 36.0;
    common::dot(painter, (legend_left, vertical + 7.0), 4.0, slice.color);
    common::label(painter, (legend_left + 12.0, vertical), slice.label);
    let foreground = painter.theme().foreground;
    painter.text(
      Font::ui(13.0).bold(),
      (width - 56.0, vertical),
      format_args!("{:.1}%", slice.value / total * 100.0),
      foreground,
    );
  }
  common::label(
    painter,
    (12.0, height - 18.0),
    "将鼠标移到扇区，查看详细数值",
  );
  if let (Some(index), Some(point)) = (hovered, pointer) {
    let slice = &slices[index];
    let value = if donut {
      format!("{:.0} 次", slice.value)
    } else {
      format!("¥{:.0}", slice.value)
    };
    common::tooltip(
      painter,
      point,
      &format!(
        "{} · {} · {:.1}%",
        slice.label,
        value,
        slice.value / total * 100.0
      ),
    );
  }
}
