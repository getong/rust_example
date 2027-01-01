//! Flagship Spring Physics Showcase.
//!
//! Run with: `cargo run --example spring`
//!
//! Click "Toggle All" repeatedly (even mid-flight!) to feel how analytical
//! damped springs preserve physical velocity on interruption, compared directly
//! against a standard duration-based `EaseOutCubic` curve.

use std::time::Duration;

use gpui::{
  App, Bounds, Context, FontWeight, Window, WindowBounds, WindowOptions, div, linear_color_stop,
  linear_gradient, prelude::*, px, rgb, rgba, size,
};
use gpui_animation::prelude::*;

struct SpringPlayground {
  toggled: bool,
  card_expanded: bool,
}

impl SpringPlayground {
  fn render_track(
    &self,
    id: &'static str,
    label: &'static str,
    subtitle: &'static str,
    color: u32,
    transition: impl Transition + 'static,
    duration: Duration,
  ) -> impl IntoElement {
    let toggled = self.toggled;
    let travel = px(310.0);

    div()
      .flex()
      .flex_col()
      .gap_1p5()
      .w_full()
      .child(
        div()
          .flex()
          .flex_row()
          .items_center()
          .justify_between()
          .child(
            div()
              .text_xs()
              .font_weight(FontWeight::SEMIBOLD)
              .text_color(rgb(0xe2e8f0))
              .child(label),
          )
          .child(div().text_xs().text_color(rgb(0x64748b)).child(subtitle)),
      )
      .child(
        div()
          .relative()
          .w_full()
          .h(px(34.0))
          .rounded(px(17.0))
          .bg(rgb(0x131722))
          .border_1()
          .border_color(rgb(0x1f2637))
          .p(px(3.0))
          .child(
            div()
              .id(id)
              .relative()
              .w(px(72.0))
              .h_full()
              .rounded(px(14.0))
              .bg(rgb(color))
              .left(px(0.0))
              .with_transition(id)
              .transition_when_else(
                toggled,
                duration,
                transition,
                move |s| s.left(travel),
                |s| s.left(px(0.0)),
              ),
          ),
      )
  }
}

impl Render for SpringPlayground {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let expanded = self.card_expanded;
    let accent_grad = linear_gradient(
      135.0,
      linear_color_stop(rgb(0x38bdf8), 0.0),
      linear_color_stop(rgb(0x818cf8), 1.0),
    );

    div()
      .id("spring-root")
      .size_full()
      .flex()
      .flex_col()
      .items_center()
      .justify_center()
      .gap_5()
      .p_6()
      .bg(rgb(0x0b0d12))
      .text_color(rgb(0xf8fafc))
      // Header + Toggle button
      .child(
        div()
          .w(px(440.0))
          .flex()
          .flex_row()
          .items_center()
          .justify_between()
          .child(
            div()
              .flex()
              .flex_col()
              .gap_0p5()
              .child(
                div()
                  .text_lg()
                  .font_weight(FontWeight::SEMIBOLD)
                  .child("Spring Physics Race"),
              )
              .child(
                div()
                  .text_xs()
                  .text_color(rgb(0x64748b))
                  .child("Click rapidly mid-flight to test velocity continuity"),
              ),
          )
          .child(
            div()
              .id("spring-fire-btn")
              .px_4()
              .h(px(34.0))
              .rounded(px(9.0))
              .bg(rgb(0x2563eb))
              .flex()
              .items_center()
              .justify_center()
              .text_xs()
              .font_weight(FontWeight::SEMIBOLD)
              .cursor_pointer()
              .child(if self.toggled {
                "← Reverse"
              } else {
                "Launch →"
              })
              .with_transition("spring-fire-btn")
              .on_click(cx.listener(|this, _, _, cx| {
                this.toggled = !this.toggled;
                cx.notify();
              }))
              .transition_on_hover(
                Duration::from_millis(140),
                Spring::snappy(),
                |hovered, s| {
                  if *hovered {
                    s.bg(rgb(0x3b82f6))
                  } else {
                    s.origin()
                  }
                },
              ),
          ),
      )
      // Tracks comparing spring presets + custom spring + cubic easing
      .child(
        div()
          .w(px(440.0))
          .p_5()
          .rounded(px(14.0))
          .bg(rgb(0x10131b))
          .border_1()
          .border_color(rgb(0x1e2433))
          .flex()
          .flex_col()
          .gap_4()
          .child(self.render_track(
            "track-snappy",
            "Spring::snappy()",
            "k=420, c=41 · Crisp UI",
            0x38bdf8,
            Spring::snappy(),
            Duration::ZERO,
          ))
          .child(self.render_track(
            "track-smooth",
            "Spring::smooth()",
            "k=260, c=32 · Silky drawer",
            0x818cf8,
            Spring::smooth(),
            Duration::ZERO,
          ))
          .child(self.render_track(
            "track-bouncy",
            "Spring::bouncy()",
            "k=300, c=22 · Controlled overshoot",
            0xf43f5e,
            Spring::bouncy(),
            Duration::ZERO,
          ))
          .child(self.render_track(
            "track-wobble",
            "Spring::new(160, 12)",
            "Underdamped · Elastic",
            0xf59e0b,
            Spring::new(160.0, 12.0),
            Duration::ZERO,
          ))
          .child(self.render_track(
            "track-cubic",
            "EaseOutCubic (280ms)",
            "Duration curve for comparison",
            0x64748b,
            EaseOutCubic,
            Duration::from_millis(280),
          )),
      )
      // Expandable Spring Card
      .child(
        div()
          .id("spring-card")
          .w(px(260.0))
          .h(px(52.0))
          .rounded(px(14.0))
          .bg(rgb(0x121622))
          .border_1()
          .border_color(rgb(0x242c40))
          .overflow_hidden()
          .cursor_pointer()
          .with_transition("spring-card")
          .on_click(cx.listener(|this, _, _, cx| {
            this.card_expanded = !this.card_expanded;
            cx.notify();
          }))
          .transition_when_else(
            expanded,
            Duration::ZERO,
            Spring::bouncy(),
            |s| {
              s.w(px(440.0))
                .h(px(120.0))
                .border_color(rgb(0x38bdf8))
                .bg(rgb(0x141b2d))
            },
            |s| {
              s.w(px(260.0))
                .h(px(52.0))
                .border_color(rgb(0x242c40))
                .bg(rgb(0x121622))
            },
          )
          .child(
            div()
              .w(px(440.0))
              .p_3()
              .flex()
              .flex_col()
              .gap_2()
              .child(
                div()
                  .flex()
                  .flex_row()
                  .items_center()
                  .gap_3()
                  .child(div().size(px(26.0)).rounded(px(7.0)).bg(accent_grad))
                  .child(
                    div()
                      .text_sm()
                      .font_weight(FontWeight::SEMIBOLD)
                      .child(if expanded {
                        "Expanded Spring Card (click to collapse)"
                      } else {
                        "Click to spring-expand card"
                      }),
                  ),
              )
              .child(
                div()
                  .id("spring-card-body")
                  .text_xs()
                  .text_color(rgba(0x94a3b8ff))
                  .opacity(0.0)
                  .with_transition("spring-card-body")
                  .transition_when_else(
                    expanded,
                    Duration::from_millis(220),
                    Delay::new(Duration::from_millis(60), EaseOutCubic),
                    |s| s.opacity(1.0),
                    |s| s.opacity(0.0),
                  )
                  .child(
                    "Width, height, border color, and delayed body copy all animate on GPUI VSync \
                     frames with zero background threads.",
                  ),
              ),
          ),
      )
  }
}

fn main() {
  gpui_platform::application().run(|cx: &mut App| {
    let bounds = Bounds::centered(None, size(px(560.0), px(620.0)), cx);
    cx.open_window(
      WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
      },
      |_, cx| {
        cx.new(|_| SpringPlayground {
          toggled: false,
          card_expanded: false,
        })
      },
    )
    .detach();
  });
}
