use std::time::Duration;

use gpui::{
  App, Bounds, Context, FontWeight, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb,
  rgba, size,
};
use gpui_animation::prelude::*;

struct SizeAndLayoutDemo;

impl Render for SizeAndLayoutDemo {
  fn render(&mut self, _window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let bars: [(&'static str, &'static str, u32, f32); 4] = [
      ("bar-1", "Elastic Width", 0x38bdf8, 280.0),
      ("bar-2", "Spring Dock Pill", 0xa855f7, 250.0),
      ("bar-3", "Smooth Drawer Chip", 0x10b981, 300.0),
      ("bar-4", "Snappy Badge", 0xf59e0b, 220.0),
    ];

    div()
      .id("root")
      .flex()
      .flex_col()
      .size_full()
      .justify_center()
      .items_center()
      .gap_6()
      .bg(rgb(0x0b0d12))
      .text_color(rgb(0xf1f5f9))
      .child(
        div()
          .flex()
          .flex_col()
          .items_center()
          .gap_1()
          .child(
            div()
              .text_lg()
              .font_weight(FontWeight::SEMIBOLD)
              .child("Size, Radius & Margin Morphing"),
          )
          .child(
            div()
              .text_xs()
              .text_color(rgb(0x64748b))
              .child("Hover each pill to watch width, margin, height & corner radius animate"),
          ),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .w(px(380.0))
          .gap_3()
          .p_5()
          .rounded(px(14.0))
          .bg(rgb(0x10131b))
          .border_1()
          .border_color(rgb(0x1e2433))
          .children(bars.into_iter().map(|(id, label, accent, expanded_w)| {
            div()
              .id(id)
              .h(px(40.0))
              .w(px(160.0))
              .ml_0()
              .px_4()
              .rounded(px(10.0))
              .bg(rgba((accent << 8) | 0x22))
              .border_1()
              .border_color(rgba((accent << 8) | 0x55))
              .flex()
              .items_center()
              .text_sm()
              .font_weight(FontWeight::MEDIUM)
              .text_color(rgb(accent))
              .child(label)
              .with_transition(id)
              .transition_on_hover(
                Duration::from_millis(320),
                Spring::bouncy(),
                move |hovered, state| {
                  if *hovered {
                    state
                      .w(px(expanded_w))
                      .h(px(48.0))
                      .ml(px(20.0))
                      .rounded(px(24.0))
                      .bg(rgba((accent << 8) | 0x38))
                      .border_color(rgb(accent))
                  } else {
                    state.origin()
                  }
                },
              )
          })),
      )
  }
}

fn main() {
  gpui_platform::application().run(|cx: &mut App| {
    let bounds = Bounds::centered(None, size(px(520.0), px(420.0)), cx);
    cx.open_window(
      WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
      },
      |_, cx| cx.new(|_| SizeAndLayoutDemo),
    )
    .detach();
  });
}
