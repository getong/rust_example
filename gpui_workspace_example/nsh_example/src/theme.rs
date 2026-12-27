use gpui_kit::{
  Hsla,
  component::{Theme, ThemeMode},
};
use nsh::{AdaptiveColor, Appearance};

fn color(value: Hsla) -> nsh::Hsla {
  nsh::Hsla {
    h: value.h,
    s: value.s,
    l: value.l,
    a: value.a,
  }
}

pub fn appearance(mode: ThemeMode) -> Appearance {
  if mode.is_dark() {
    Appearance::Dark
  } else {
    Appearance::Light
  }
}

pub fn nsh_theme(theme: &Theme) -> nsh::Theme {
  let mut nsh = nsh::Theme::default();
  let colors = &theme.colors;
  for (name, value) in [
    ("background", colors.background),
    ("foreground", colors.foreground),
    ("card", colors.group_box),
    ("card-foreground", colors.group_box_foreground),
    ("popover", colors.popover),
    ("popover-foreground", colors.popover_foreground),
    ("primary", colors.primary),
    ("primary-foreground", colors.primary_foreground),
    ("secondary", colors.secondary),
    ("secondary-foreground", colors.secondary_foreground),
    ("muted", colors.muted),
    ("muted-foreground", colors.muted_foreground),
    ("accent", colors.accent),
    ("accent-foreground", colors.accent_foreground),
    ("destructive", colors.danger),
    ("destructive-foreground", colors.danger_foreground),
    ("border", colors.border),
    ("input", colors.input),
    ("ring", colors.ring),
    ("chart-1", colors.chart_1),
    ("chart-2", colors.chart_2),
    ("chart-3", colors.chart_3),
    ("chart-4", colors.chart_4),
    ("chart-5", colors.chart_5),
    ("sidebar", colors.sidebar),
    ("sidebar-foreground", colors.sidebar_foreground),
    ("sidebar-primary", colors.sidebar_primary),
    (
      "sidebar-primary-foreground",
      colors.sidebar_primary_foreground,
    ),
    ("sidebar-accent", colors.sidebar_accent),
    (
      "sidebar-accent-foreground",
      colors.sidebar_accent_foreground,
    ),
    ("sidebar-border", colors.sidebar_border),
    ("sidebar-ring", colors.ring),
  ] {
    nsh.set_color(name, AdaptiveColor::from(color(value)));
  }
  nsh.set_number("radius", f32::from(theme.radius));
  nsh.set_font(nsh_core::element::FONT_SANS, theme.font_family.to_string());
  nsh.set_font(
    nsh_core::element::FONT_MONO,
    theme.mono_font_family.to_string(),
  );
  nsh
}

pub fn apply(view: &gpui::Entity<nsh::AppView>, cx: &mut gpui::App) {
  use gpui_kit::component::ActiveTheme;
  let theme = cx.theme();
  let converted = nsh_theme(theme);
  let mode = appearance(theme.mode);
  view.update(cx, |view, cx| {
    view.set_theme(Some(converted), cx);
    view.set_appearance(mode, cx);
  });
}

#[cfg(test)]
mod tests {
  use nsh::Color;

  use super::*;

  #[test]
  fn colors_convert_to_rgba() {
    assert_eq!(
      Color::from(color(gpui_kit::rgb(0x336699).into())),
      Color(0x336699ff)
    );
    assert_eq!(
      Color::from(color(gpui_kit::transparent_black())),
      Color(0x0000_0000)
    );
  }

  #[test]
  fn the_current_modes_resolved_colors_are_shadcns_tokens() {
    let mut theme = Theme::default();
    theme.mode = ThemeMode::Dark;
    theme.radius = gpui_kit::px(6.0);
    theme.colors.primary = gpui_kit::rgb(0x7c3aed).into();
    let nsh = nsh_theme(&theme);
    assert_eq!(Color::from(nsh.primary.dark), Color(0x7c3aedff));
    assert_eq!(Color::from(nsh.primary.light), Color(0x7c3aedff));
    assert_eq!(nsh.radius, nsh_core::Points(6.0));
  }
}
