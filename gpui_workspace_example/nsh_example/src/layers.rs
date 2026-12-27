use gpui_kit::{
  App, Div, Global, Hsla, IntoElement, ParentElement, Styled, component::ActiveTheme, div, px,
};

pub struct Layers(pub bool);

impl Global for Layers {}

pub fn shown(cx: &App) -> bool {
  cx.try_global::<Layers>().is_none_or(|layers| layers.0)
}

pub fn nsh_colors(cx: &App) -> (Hsla, Hsla) {
  let theme = cx.theme();
  (theme.info, on(theme.info_foreground, cx))
}

pub fn widget_colors(cx: &App) -> (Hsla, Hsla) {
  let theme = cx.theme();
  (theme.warning, on(theme.warning_foreground, cx))
}

fn on(light: Hsla, cx: &App) -> Hsla {
  let theme = cx.theme();
  if theme.mode.is_dark() {
    theme.background
  } else {
    light
  }
}

pub const WIDGET_TAG: f32 = 40.0;

pub fn tag(text: &'static str, (color, foreground): (Hsla, Hsla)) -> Div {
  div()
    .px(px(5.))
    .py(px(1.))
    .rounded(px(4.))
    .bg(color)
    .text_color(foreground)
    .text_size(px(10.))
    .line_height(px(14.))
    .child(text)
}

pub fn nsh_overlay(cx: &App) -> impl IntoElement {
  let colors = nsh_colors(cx);
  div()
    .absolute()
    .inset_0()
    .border_2()
    .border_color(colors.0)
    .child(
      div()
        .absolute()
        .bottom(px(4.))
        .right(px(4.))
        .child(tag("NSH · TSX app", colors)),
    )
}

pub fn legend_item(label: &'static str, color: Hsla, cx: &App) -> impl IntoElement {
  gpui_kit::component::h_flex()
    .gap_1()
    .child(
      div()
        .size(px(10.))
        .rounded(px(2.))
        .border_2()
        .border_color(color),
    )
    .child(
      div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label),
    )
}

pub fn widget_frame(widget: impl IntoElement, cx: &App) -> Div {
  let row = gpui_kit::component::h_flex().size_full();
  if !shown(cx) {
    return row.child(widget);
  }
  let colors = widget_colors(cx);
  row
    .border(px(WIDGET_BORDER))
    .border_color(colors.0)
    .rounded(px(4.))
    .child(div().flex_1().min_w_0().h_full().child(widget))
    .child(
      div()
        .flex_none()
        .w(px(WIDGET_TAG))
        .flex()
        .justify_center()
        .child(tag("GPUI", colors)),
    )
}

pub const WIDGET_BORDER: f32 = 1.0;
