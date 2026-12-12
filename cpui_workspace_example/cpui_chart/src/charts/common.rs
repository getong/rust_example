use std::fmt::Display;

use cpui::{Color, FillRule, Font, Painter, Path, Rect};

#[derive(Clone, Copy)]
pub(super) struct Plot {
  pub(super) left: f32,
  pub(super) top: f32,
  pub(super) width: f32,
  pub(super) height: f32,
}

impl Plot {
  pub(super) fn new(painter: &Painter<'_>) -> Self {
    let (width, height) = painter.size();
    Self {
      left: 48.0,
      top: 30.0,
      width: width - 64.0,
      height: height - 88.0,
    }
  }

  pub(super) fn bottom(self) -> f32 {
    self.top + self.height
  }

  pub(super) fn x(self, fraction: f64) -> f32 {
    self.left + self.width * fraction as f32
  }

  pub(super) fn y(self, fraction: f64) -> f32 {
    self.bottom() - self.height * fraction as f32
  }

  pub(super) fn contains(self, point: (f32, f32)) -> bool {
    point.0 >= self.left
      && point.0 <= self.x(1.0)
      && point.1 >= self.top
      && point.1 <= self.bottom()
  }
}

pub(super) fn label(painter: &mut Painter<'_>, at: (f32, f32), text: impl Display) {
  let color = painter.theme().muted_foreground;
  painter.text(Font::ui(11.0), at, text, color);
}

pub(super) fn centered(
  painter: &mut Painter<'_>,
  at: (f32, f32),
  text: &str,
  size: f32,
  color: Color,
) {
  let font = Font::ui(size);
  let width = painter.measure(font, text);
  painter.text(font, (at.0 - width / 2.0, at.1), text, color);
}

pub(super) fn grid(painter: &mut Painter<'_>, plot: Plot, maximum: f64, unit: &str) {
  let border = painter.theme().border;
  label(painter, (plot.left, 4.0), unit);
  for step in 0 ..= 4 {
    let fraction = step as f64 / 4.0;
    let vertical = plot.y(fraction);
    painter.line((plot.left, vertical), (plot.x(1.0), vertical), 1.0, border);
    label(
      painter,
      (2.0, vertical - 7.0),
      format_args!("{:.0}", maximum * fraction),
    );
  }
}

pub(super) fn nice_max(values: impl Iterator<Item = f64>) -> f64 {
  let maximum = values.filter(|value| value.is_finite()).fold(0.0, f64::max);
  if maximum <= 0.0 {
    return 1.0;
  }
  let magnitude = 10.0_f64.powf(maximum.log10().floor());
  (maximum / magnitude * 1.15).ceil() * magnitude
}

pub(super) fn dot(painter: &mut Painter<'_>, center: (f32, f32), radius: f32, color: Color) {
  painter.rounded(
    Rect::new(
      center.0 - radius,
      center.1 - radius,
      radius * 2.0,
      radius * 2.0,
    ),
    radius,
    color,
  );
}

pub(super) fn polygon(painter: &mut Painter<'_>, points: &[(f32, f32)], color: Color) {
  let Some(first) = points.first() else {
    return;
  };
  let mut path = Path::new();
  path.move_to(first.0, first.1);
  for point in &points[1 ..] {
    path.line_to(point.0, point.1);
  }
  path.close();
  painter.fill_path(&path, FillRule::NonZero, color);
}

pub(super) fn legend(painter: &mut Painter<'_>, items: &[(&str, Color)]) {
  let mut horizontal = 48.0;
  let vertical = painter.size().1 - 14.0;
  for &(text, color) in items {
    dot(painter, (horizontal, vertical + 5.0), 3.5, color);
    label(painter, (horizontal + 10.0, vertical - 2.0), text);
    horizontal += painter.measure(Font::ui(11.0), text) + 34.0;
  }
}

pub(super) fn tooltip(painter: &mut Painter<'_>, at: (f32, f32), text: &str) {
  let font = Font::ui(12.0);
  let width = (painter.measure(font, text) + 22.0).min(painter.size().0 - 4.0);
  let horizontal = (at.0 + 12.0).min(painter.size().0 - width - 2.0).max(2.0);
  let vertical = (at.1 - 37.0).max(2.0).min(painter.size().1 - 32.0);
  let background = painter.theme().tooltip;
  let foreground = painter.theme().tooltip_foreground;
  painter.rounded(
    Rect::new(horizontal, vertical, width, 29.0),
    6.0,
    background,
  );
  painter.text(font, (horizontal + 10.0, vertical + 6.0), text, foreground);
}
