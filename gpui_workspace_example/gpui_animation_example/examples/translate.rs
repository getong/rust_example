use std::time::Duration;

use gpui::{
  App, Bounds, Context, FontWeight, Window, WindowBounds, WindowOptions, div, linear_color_stop,
  linear_gradient, prelude::*, px, rgb, rgba, size,
};
use gpui_animation::prelude::*;

struct TranslateDemo;

impl Render for TranslateDemo {
  fn render(&mut self, _window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    let cards: [(&'static str, &'static str, &'static str, u32, u32, f32, f32); 3] = [
      (
        "tx-card",
        "translate_x(+64)",
        "Horizontal slide",
        0xf43f5e,
        0xfb923c,
        64.0,
        0.0,
      ),
      (
        "ty-card",
        "translate_y(-14)",
        "Magnetic lift",
        0x38bdf8,
        0x6366f1,
        0.0,
        -14.0,
      ),
      (
        "txy-card",
        "translate(+42, -12)",
        "Diagonal spring glide",
        0x10b981,
        0x14b8a6,
        42.0,
        -12.0,
      ),
    ];

    div()
      .id("root")
      .flex()
      .flex_col()
      .gap_6()
      .size_full()
      .justify_center()
      .items_center()
      .bg(rgb(0x0b0d12))
      .text_color(rgb(0xf8fafc))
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
              .child("Transform Translate Showcase"),
          )
          .child(
            div()
              .text_xs()
              .text_color(rgb(0x64748b))
              .child("Zero layout reflow · Hitboxes follow the translated card"),
          ),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .gap_4()
          .children(cards.into_iter().map(|(id, title, sub, c1, c2, dx, dy)| {
            let grad = linear_gradient(
              135.0,
              linear_color_stop(rgb(c1), 0.0),
              linear_color_stop(rgb(c2), 1.0),
            );
            div()
              .id(id)
              .relative()
              .w(px(280.0))
              .h(px(68.0))
              .px_4()
              .rounded(px(12.0))
              .bg(rgb(0x121621))
              .border_1()
              .border_color(rgb(0x23293a))
              .flex()
              .flex_row()
              .items_center()
              .gap_3()
              .child(div().size(px(36.0)).rounded(px(9.0)).bg(grad))
              .child(
                div()
                  .flex()
                  .flex_col()
                  .gap_0p5()
                  .child(
                    div()
                      .text_sm()
                      .font_weight(FontWeight::SEMIBOLD)
                      .child(title),
                  )
                  .child(div().text_xs().text_color(rgba(0x94a3b8ff)).child(sub)),
              )
              .with_transition(id)
              .transition_on_hover(
                Duration::from_millis(320),
                Spring::bouncy(),
                move |hovered, state| {
                  if *hovered {
                    state
                      .translate(px(dx), px(dy))
                      .bg(rgb(0x181e2d))
                      .border_color(rgb(c1))
                  } else {
                    state.origin().translate(px(0.0), px(0.0))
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
      |_, cx| cx.new(|_| TranslateDemo),
    )
    .detach();
  });
}
