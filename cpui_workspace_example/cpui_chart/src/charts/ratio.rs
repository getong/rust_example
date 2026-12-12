use cpui::{Font, Painter, Rect};

use super::common;
use crate::data::Dataset;

pub(super) fn draw(painter: &mut Painter<'_>, data: &Dataset, pointer: Option<(f32, f32)>) {
  let width = painter.size().0;
  let left = 82.0;
  let track_width = width - left - 66.0;
  let track = painter.theme().muted;
  let foreground = painter.theme().foreground;
  let mut hovered = None;
  for (index, channel) in data.channels.iter().enumerate() {
    let vertical = 19.0 + index as f32 * 43.0;
    let ratio = channel.revenue / channel.target.max(1.0);
    common::label(painter, (0.0, vertical + 4.0), channel.label);
    painter.rounded(Rect::new(left, vertical, track_width, 21.0), 5.0, track);
    painter.rounded(
      Rect::new(
        left,
        vertical,
        track_width * ratio.clamp(0.0, 1.0) as f32,
        21.0,
      ),
      5.0,
      channel.color,
    );
    painter.text(
      Font::ui(12.0).bold(),
      (width - 53.0, vertical + 3.0),
      format_args!("{:.0}%", ratio * 100.0),
      foreground,
    );
    if pointer.is_some_and(|point| {
      point.0 >= left
        && point.0 <= left + track_width
        && point.1 >= vertical
        && point.1 <= vertical + 21.0
    }) {
      hovered = Some(channel);
    }
  }
  for fraction in [0.0, 0.5, 1.0] {
    common::label(
      painter,
      (left + track_width * fraction - 6.0, 244.0),
      format_args!("{:.0}%", fraction * 100.0),
    );
  }
  if let (Some(channel), Some(point)) = (hovered, pointer) {
    common::tooltip(
      painter,
      point,
      &format!(
        "{} · ¥{:.0} / 目标 ¥{:.0}",
        channel.label, channel.revenue, channel.target
      ),
    );
  }
}
