use std::time::Duration;

use gpui::{
  App, Bounds, Context, FontWeight, Window, WindowBounds, WindowOptions, div, linear_color_stop,
  linear_gradient, prelude::*, px, rgb, rgba, size,
};
use gpui_animation::prelude::*;

struct HoverColorDemo {
  hovered: bool,
}

impl Render for HoverColorDemo {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let backdrop_idle = linear_gradient(
      135.0,
      linear_color_stop(rgb(0x0f172a), 0.0),
      linear_color_stop(rgb(0x1e1b4b), 1.0),
    );
    let backdrop_hover = linear_gradient(
      225.0,
      linear_color_stop(rgb(0x132a2e), 0.0),
      linear_color_stop(rgb(0x311042), 1.0),
    );

    let aurora_a = linear_gradient(
      35.0,
      linear_color_stop(rgb(0xf59e0b), 0.0),
      linear_color_stop(rgb(0xef4444), 1.0),
    );
    let aurora_b = linear_gradient(
      215.0,
      linear_color_stop(rgb(0x06b6d4), 0.0),
      linear_color_stop(rgb(0x8b5cf6), 1.0),
    );

    let emerald_a = linear_gradient(
      45.0,
      linear_color_stop(rgb(0x10b981), 0.0),
      linear_color_stop(rgb(0x0ea5e9), 1.0),
    );
    let emerald_b = linear_gradient(
      225.0,
      linear_color_stop(rgb(0xf43f5e), 0.0),
      linear_color_stop(rgb(0xa855f7), 1.0),
    );

    div()
      .id("backdrop")
      .flex()
      .flex_col()
      .gap_5()
      .size_full()
      .justify_center()
      .items_center()
      .p_6()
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
              .child("Gradient & HSLA Color Transitions"),
          )
          .child(
            div()
              .text_xs()
              .text_color(rgba(0xe2e8f0a8))
              .child("Move in/out of the window, hover cards, or click the backdrop"),
          ),
      )
      // Card 1: typography + background color morph
      .child(
        div()
          .id("morph-banner")
          .relative()
          .w(px(360.0))
          .h(px(56.0))
          .rounded(px(12.0))
          .border_1()
          .border_color(rgba(0xffffff22))
          .bg(rgba(0xffffff10))
          .text_color(rgb(0xe2e8f0))
          .flex()
          .items_center()
          .justify_center()
          .text_base()
          .font_weight(FontWeight::MEDIUM)
          .child("Hover to morph color, border & glow")
          .with_transition("morph-banner")
          .transition_on_hover(
            Duration::from_millis(260),
            EaseOutCubic,
            |hovered, state| {
              if *hovered {
                state
                  .bg(rgba(0x38bdf828))
                  .border_color(rgb(0x38bdf8))
                  .text_color(rgb(0x7dd3fc))
                  .translate_y(px(-2.0))
              } else {
                state.origin().translate_y(px(0.0))
              }
            },
          ),
      )
      // Row of gradient tiles + alpha glass tile
      .child(
        div()
          .flex()
          .flex_row()
          .gap_4()
          .child(
            div()
              .id("aurora-tile")
              .relative()
              .w(px(172.0))
              .h(px(110.0))
              .rounded(px(14.0))
              .p_4()
              .flex()
              .flex_col()
              .justify_end()
              .bg(aurora_a)
              .child(
                div()
                  .text_sm()
                  .font_weight(FontWeight::SEMIBOLD)
                  .child("Aurora Shift"),
              )
              .child(
                div()
                  .text_xs()
                  .text_color(rgba(0xffffffcc))
                  .child("Angle + 2-stop gradient"),
              )
              .with_transition("aurora-tile")
              .transition_on_hover(
                Duration::from_millis(420),
                EaseInOutCubic,
                move |hovered, state| {
                  if *hovered {
                    state.bg(aurora_b).translate_y(px(-4.0))
                  } else {
                    state.origin().translate_y(px(0.0))
                  }
                },
              ),
          )
          .child(
            div()
              .id("emerald-tile")
              .relative()
              .w(px(172.0))
              .h(px(110.0))
              .rounded(px(14.0))
              .p_4()
              .flex()
              .flex_col()
              .justify_end()
              .bg(emerald_a)
              .opacity(1.0)
              .child(
                div()
                  .text_sm()
                  .font_weight(FontWeight::SEMIBOLD)
                  .child("Chroma Fade"),
              )
              .child(
                div()
                  .text_xs()
                  .text_color(rgba(0xffffffcc))
                  .child("Shortest-path HSLA"),
              )
              .with_transition("emerald-tile")
              .transition_on_hover(
                Duration::from_millis(380),
                Spring::smooth(),
                move |hovered, state| {
                  if *hovered {
                    state.bg(emerald_b).translate_y(px(-4.0))
                  } else {
                    state.origin().translate_y(px(0.0))
                  }
                },
              ),
          ),
      )
      // Full-window ambient gradient + click pulse + clean return to origin()
      .with_transition("backdrop")
      .on_hover(cx.listener(|this, hovered, _, cx| {
        this.hovered = *hovered;
        cx.notify();
      }))
      .transition_when(
        self.hovered,
        Duration::from_millis(550),
        EaseOutCubic,
        move |this| this.bg(backdrop_hover),
      )
      .transition_on_click(Duration::from_millis(280), EaseOutCubic, |_, state| {
        state.bg(rgb(0x1d4ed8))
      })
      .transition_on_hover(
        Duration::from_millis(550),
        EaseOutCubic,
        move |hovered, state| {
          if *hovered {
            state.bg(backdrop_hover)
          } else {
            state.origin()
          }
        },
      )
      .bg(backdrop_idle)
  }
}

fn main() {
  gpui_platform::application().run(|cx: &mut App| {
    let bounds = Bounds::centered(None, size(px(540.0), px(420.0)), cx);
    cx.open_window(
      WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
      },
      |_, cx| cx.new(|_| HoverColorDemo { hovered: false }),
    )
    .detach();
  });
}
