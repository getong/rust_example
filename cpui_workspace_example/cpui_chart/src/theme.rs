use cpui::{Color, Theme};

pub(crate) const COLORS: [Color; 5] = [
  Color::hex(0x5470ed),
  Color::hex(0x2ab7a0),
  Color::hex(0xf5b45b),
  Color::hex(0x9b80df),
  Color::hex(0xef8597),
];

pub(crate) fn light() -> Theme {
  let mut theme = Theme::light()
    .with_accent(COLORS[0])
    .with_font_size(14.0)
    .with_radius(8.0);
  theme.background = Color::hex(0xf5f7fb);
  theme.surface = Color::hex(0xffffff);
  theme.foreground = Color::hex(0x25324b);
  theme.muted_foreground = Color::hex(0x748098);
  theme.border = Color::hex(0xe8edf5);
  theme
}

pub(crate) fn dark() -> Theme {
  let mut theme = Theme::dark()
    .with_accent(Color::hex(0x91a3ff))
    .with_font_size(14.0)
    .with_radius(8.0);
  theme.background = Color::hex(0x111722);
  theme.surface = Color::hex(0x1a2231);
  theme.foreground = Color::hex(0xe6ecf7);
  theme.muted_foreground = Color::hex(0x99a8be);
  theme.border = Color::hex(0x2c374a);
  theme
}
