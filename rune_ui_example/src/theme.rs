use rune::{Color, El, TextStyle, text};
use rune_kit::Kit;

pub(crate) const ACCENTS: [u32; 5] = [0x5664ed, 0x20b4a0, 0xf0b453, 0x9b80df, 0xec839b];

pub(crate) struct Theme {
  pub(crate) kit: Kit,
  pub(crate) page: Color,
  pub(crate) surface: Color,
  pub(crate) text: Color,
  pub(crate) muted: Color,
  pub(crate) line: Color,
  pub(crate) soft: Color,
  pub(crate) accent: Color,
  pub(crate) accent_soft: Color,
  pub(crate) positive: Color,
}

impl Theme {
  pub(crate) fn new(dark: bool) -> Self {
    let mut kit = Kit::neutral(dark);
    let (page, surface, text, muted, line, soft, accent_soft) = if dark {
      (
        0x111623, 0x1b2233, 0xe8edf7, 0x929eb7, 0x30394e, 0x222b40, 0x30395d,
      )
    } else {
      (
        0xf5f7fc, 0xffffff, 0x293650, 0x8591a9, 0xe8edf6, 0xf8f9fd, 0xeef0ff,
      )
    };
    kit.c.page = Color::srgb(page);
    kit.c.bg_base = Color::srgb(surface);
    kit.c.text_base = Color::srgb(text);
    kit.c.text_muted = Color::srgb(muted);
    kit.c.border_base = Color::srgb(line);
    kit.c.text_accent = Color::srgb(if dark { 0x9ca6ff } else { ACCENTS[0] });
    kit.c.border_focus = kit.c.text_accent;
    Self {
      page: Color::srgb(page),
      surface: Color::srgb(surface),
      text: Color::srgb(text),
      muted: Color::srgb(muted),
      line: Color::srgb(line),
      soft: Color::srgb(soft),
      accent: kit.c.text_accent,
      accent_soft: Color::srgb(accent_soft),
      positive: Color::srgb(if dark { 0x51d2bb } else { 0x16a590 }),
      kit,
    }
  }

  pub(crate) fn label(&self, value: impl Into<String>, size: f32, weight: f32) -> El {
    text(value.into())
      .font(TextStyle::new(size, weight))
      .color(self.text)
  }

  pub(crate) fn note(&self, value: impl Into<String>) -> El {
    self.label(value, 12.0, 400.0).color(self.muted)
  }
}
