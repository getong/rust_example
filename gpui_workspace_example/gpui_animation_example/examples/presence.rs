//! Presence (mount/unmount lifecycle) + Staggered Delay Showcase.
//!
//! Run with: `cargo run --example presence`
//!
//! Demonstrates `Presence` keeping a modal mounted while its exit animation
//! finishes before cleanly removing it from the element tree — no manual
//! `smol::Timer` cleanup needed.

use std::time::Duration;

use gpui::{
  App, Bounds, Context, ElementId, FontWeight, Window, WindowBounds, WindowOptions, div,
  prelude::*, px, rgb, size,
};
use gpui_animation::prelude::*;

struct PresenceDemo {
  show_modal: bool,
  show_list: bool,
}

impl Render for PresenceDemo {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let modal = Presence::new(
      "demo-modal",
      self.show_modal,
      Duration::from_millis(260),
      EaseOutCubic,
    )
    .sample(window, cx);

    let phase_label = match modal.phase {
      PresencePhase::Entering => "Entering",
      PresencePhase::Present => "Present",
      PresencePhase::Exiting => "Exiting",
      PresencePhase::Absent => "Absent (unmounted)",
    };

    let items: [(&'static str, u32); 4] = [
      ("SSH Production Cluster", 0x38bdf8),
      ("Staging API Gateway", 0x818cf8),
      ("Analytics Replica DB", 0x10b981),
      ("Edge Worker Node", 0xf59e0b),
    ];

    div()
      .id("presence-root")
      .relative()
      .size_full()
      .flex()
      .flex_col()
      .items_center()
      .justify_center()
      .gap_5()
      .p_6()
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
              .child("Presence & Staggered Reveal"),
          )
          .child(div().text_xs().text_color(rgb(0x64748b)).child(format!(
            "Modal phase: {phase_label} · progress {:.2}",
            modal.progress
          ))),
      )
      // Action buttons
      .child(
        div()
          .flex()
          .flex_row()
          .gap_3()
          .child(
            div()
              .id("toggle-modal-btn")
              .px_4()
              .h(px(34.0))
              .rounded(px(9.0))
              .bg(rgb(0x2563eb))
              .flex()
              .items_center()
              .text_xs()
              .font_weight(FontWeight::SEMIBOLD)
              .cursor_pointer()
              .child(if self.show_modal {
                "Close Modal"
              } else {
                "Open Modal (Presence)"
              })
              .with_transition("toggle-modal-btn")
              .on_click(cx.listener(|this, _, _, cx| {
                this.show_modal = !this.show_modal;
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
          )
          .child(
            div()
              .id("toggle-list-btn")
              .px_4()
              .h(px(34.0))
              .rounded(px(9.0))
              .bg(rgb(0x161b26))
              .border_1()
              .border_color(rgb(0x2a3245))
              .flex()
              .items_center()
              .text_xs()
              .font_weight(FontWeight::SEMIBOLD)
              .cursor_pointer()
              .child(if self.show_list {
                "Hide Staggered List"
              } else {
                "Reveal Staggered List"
              })
              .with_transition("toggle-list-btn")
              .on_click(cx.listener(|this, _, _, cx| {
                this.show_list = !this.show_list;
                cx.notify();
              }))
              .transition_on_hover(
                Duration::from_millis(140),
                Spring::snappy(),
                |hovered, s| {
                  if *hovered {
                    s.bg(rgb(0x202736))
                  } else {
                    s.origin()
                  }
                },
              ),
          ),
      )
      // Staggered list using `Delay` + `EaseOutCubic`
      .child(div().w(px(360.0)).flex().flex_col().gap_2().children(
        items.into_iter().enumerate().map(|(i, (name, accent))| {
          let show = self.show_list;
          let delay = Duration::from_millis((i as u64) * 55);
          let row_id = format!("stagger-row-{i}");
          div()
            .id(ElementId::Name(row_id.clone().into()))
            .relative()
            .h(px(42.0))
            .px_3p5()
            .rounded(px(10.0))
            .bg(rgb(0x111520))
            .border_1()
            .border_color(rgb(0x1e2536))
            .flex()
            .flex_row()
            .items_center()
            .gap_2p5()
            .opacity(0.0)
            .left(px(18.0))
            .child(div().size(px(8.0)).rounded_full().bg(rgb(accent)))
            .child(div().text_sm().child(name))
            .with_transition(ElementId::Name(row_id.into()))
            .transition_when_else(
              show,
              Duration::from_millis(260),
              Delay::new(delay, EaseOutCubic),
              |s| s.opacity(1.0).left(px(0.0)),
              |s| s.opacity(0.0).left(px(18.0)),
            )
        }),
      ))
      // Modal overlay: truly unmounted once `modal.is_mounted()` is false!
      .when(modal.is_mounted(), |el| {
        let p = modal.progress;
        let y_offset = px((1.0 - p) * 16.0);
        el.child(
          div()
            .id("presence-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.55 * p))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
              this.show_modal = false;
              cx.notify();
            }))
            .child(
              div()
                .id("presence-dialog")
                .relative()
                .top(y_offset)
                .opacity(p)
                .w(px(340.0))
                .p_5()
                .rounded(px(14.0))
                .bg(rgb(0x131824))
                .border_1()
                .border_color(rgb(0x2b344a))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_3()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                  div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Presence-Managed Modal"),
                )
                .child(div().text_xs().text_color(rgb(0x94a3b8)).child(
                  "When you click outside or Close, this dialog stays mounted just long enough to \
                   finish its exit dissolve, then unmounts cleanly.",
                ))
                .child(
                  div()
                    .id("modal-close-btn")
                    .mt_1()
                    .h(px(32.0))
                    .px_3()
                    .rounded(px(8.0))
                    .bg(rgb(0x2563eb))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child("Dismiss")
                    .on_click(cx.listener(|this, _, _, cx| {
                      this.show_modal = false;
                      cx.notify();
                    })),
                ),
            ),
        )
      })
  }
}

fn main() {
  gpui_platform::application().run(|cx: &mut App| {
    let bounds = Bounds::centered(None, size(px(520.0), px(460.0)), cx);
    cx.open_window(
      WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
      },
      |_, cx| {
        cx.new(|_| PresenceDemo {
          show_modal: false,
          show_list: true,
        })
      },
    )
    .detach();
  });
}
