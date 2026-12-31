//! GPUI desktop showcase for `nshs`.
//!
//! `cargo run` opens this window; the sidebar selects one of the 11 demos,
//! the toolbar re-runs a demo or all of them, and the right pane switches
//! between the captured output, the TypeScript source and the Rust driver.

use gpui_kit::{
  assets::Assets,
  component::{
    button::{Button, ButtonVariants},
    h_flex, v_flex, ActiveTheme, Theme, ThemeMode,
  },
  div,
  prelude::FluentBuilder,
  px, size, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
  Render, StatefulInteractiveElement, Styled, Subscription, TaskExt, TitlebarOptions, Window,
  WindowBounds, WindowOptions,
};

use crate::demos::DEMOS;

enum Pane {
  Output,
  TypeScript,
  Rust,
}

struct NshsShowcase {
  active: usize,
  show_all: bool,
  outputs: Vec<String>,
  all_output: String,
  pane: Pane,
  status: String,
  _theme: Subscription,
}

impl NshsShowcase {
  fn new(cx: &mut Context<Self>) -> Self {
    let subscription = cx.observe_global::<Theme>(|_, cx| cx.notify());
    let mut outputs = Vec::with_capacity(DEMOS.len());
    let mut all_output = String::new();
    for demo in DEMOS {
      match (demo.run)() {
        Ok(report) => {
          all_output.push_str(&report);
          all_output.push('\n');
          outputs.push(report);
        }
        Err(e) => outputs.push(format!("error[{}]: {e}", demo.name)),
      }
    }
    Self {
      active: 0,
      show_all: false,
      outputs,
      all_output,
      pane: Pane::Output,
      status: format!("{} demos ready · click any demo to inspect", DEMOS.len()),
      _theme: subscription,
    }
  }

  fn run_one(&mut self, index: usize, cx: &mut Context<Self>) {
    let demo = &DEMOS[index];
    self.active = index;
    self.show_all = false;
    self.pane = Pane::Output;
    self.status = format!("running {}...", demo.name);
    cx.notify();
    self.outputs[index] = match (demo.run)() {
      Ok(report) => {
        self.status = format!("{} completed · {} lines", demo.name, report.lines().count());
        report
      }
      Err(e) => {
        self.status = format!("{} failed: {e}", demo.name);
        format!("error: {e}")
      }
    };
    cx.notify();
  }

  fn run_all(&mut self, cx: &mut Context<Self>) {
    self.status = "running all demos...".to_string();
    cx.notify();
    let mut all = String::new();
    for (index, demo) in DEMOS.iter().enumerate() {
      match (demo.run)() {
        Ok(report) => {
          all.push_str(&report);
          all.push('\n');
          self.outputs[index] = report;
        }
        Err(e) => {
          let text = format!("error[{}]: {e}", demo.name);
          all.push_str(&text);
          all.push('\n');
          self.outputs[index] = text;
        }
      }
    }
    self.all_output = all;
    self.show_all = true;
    self.pane = Pane::Output;
    self.status = format!("all {} demos completed", DEMOS.len());
    cx.notify();
  }

  fn current_report(&self) -> &str {
    if self.show_all {
      &self.all_output
    } else {
      &self.outputs[self.active]
    }
  }

  fn source_files(name: &str) -> (Option<&'static str>, &'static str) {
    let ts = match name {
      "language" => Some("language_showcase.ts"),
      "diagnostics" => Some("typed_validation.ts"),
      "host_bridge" => Some("host_bridge.ts"),
      "async_demo" => Some("async_pipeline.ts"),
      "stdlib" => Some("stdlib_demo.ts"),
      "modules" => Some("multi/main.ts"),
      _ => None,
    };
    let rust = match name {
      "basics" => "src/demos/basics.rs",
      "language" => "src/demos/language.rs",
      "diagnostics" => "src/demos/diagnostics.rs",
      "host_bridge" => "src/demos/host_bridge.rs",
      "async_demo" => "src/demos/async_demo.rs",
      "engines" => "src/demos/engines.rs",
      "gc" => "src/demos/gc.rs",
      "binary" => "src/demos/binary.rs",
      "js_output" => "src/demos/js_output.rs",
      "stdlib" => "src/demos/stdlib.rs",
      "modules" => "src/demos/modules.rs",
      _ => "src/demos/mod.rs",
    };
    (ts, rust)
  }

  fn load_source(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| format!("cannot read {}: {e}", path.display()))
  }
}

impl Render for NshsShowcase {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let (bg, fg, border, muted, muted_fg, accent, mono_family, mono_size, dark) = {
      let theme = cx.theme();
      (
        theme.background,
        theme.foreground,
        theme.border,
        theme.muted,
        theme.muted_foreground,
        theme.accent,
        theme.mono_font_family.clone(),
        theme.mono_font_size,
        theme.mode.is_dark(),
      )
    };

    let active = self.active.min(DEMOS.len() - 1);
    let demo = &DEMOS[active];
    let title = demo.title;
    let (body, body_label) = match self.pane {
      Pane::Output => (self.current_report().to_string(), "Output".to_string()),
      Pane::TypeScript => {
        let (ts, _) = Self::source_files(demo.name);
        match ts {
          Some(file) => (
            Self::load_source(&std::path::Path::new(crate::TS_DIR).join(file)),
            format!("ts/{file}"),
          ),
          None => (
            "This demo embeds its TypeScript source in the Rust driver.\nSwitch to the Rust tab \
             to inspect the inline script."
              .to_string(),
            "TypeScript source".to_string(),
          ),
        }
      }
      Pane::Rust => {
        let (_, rust) = Self::source_files(demo.name);
        (
          Self::load_source(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rust)),
          rust.to_string(),
        )
      }
    };

    let mut lines = v_flex().gap_1();
    for (i, line) in body.lines().take(320).enumerate() {
      let is_separator = line.starts_with("====");
      lines = lines.child(
        div()
          .font_family(mono_family.clone())
          .text_size(mono_size)
          .whitespace_nowrap()
          .when(is_separator, |this| {
            this.text_color(accent).font_weight(FontWeight::SEMIBOLD)
          })
          .child(format!("{:>3}  {}", i + 1, line)),
      );
    }
    if body.lines().count() > 320 {
      lines = lines.child(
        div()
          .font_family(mono_family.clone())
          .text_xs()
          .text_color(muted_fg)
          .child("... truncated (showing first 320 lines)"),
      );
    }

    let mut sidebar = v_flex()
      .w(px(290.0))
      .h_full()
      .flex_shrink_0()
      .border_r_1()
      .border_color(border)
      .bg(muted)
      .p_3()
      .gap_1()
      .child(
        div()
          .p_2()
          .pb_3()
          .child(
            div()
              .font_weight(FontWeight::BOLD)
              .text_sm()
              .child(format!("DEMOS · {}", DEMOS.len())),
          )
          .child(
            div()
              .text_xs()
              .text_color(muted_fg)
              .child("nshs TypeScript compiler / VM"),
          ),
      );

    sidebar = sidebar.child(
      Button::new("showcase-all")
        .label("All demos")
        .w_full()
        .compact()
        .when(self.show_all, |this| this.primary())
        .when(!self.show_all, |this| this.ghost())
        .on_click(cx.listener(|view, _, _, cx| {
          view.show_all = true;
          view.pane = Pane::Output;
          view.status = format!("{} demos combined", DEMOS.len());
          cx.notify();
        })),
    );

    for (index, item) in DEMOS.iter().enumerate() {
      let selected = !self.show_all && index == active;
      let label = item
        .title
        .split_once(". ")
        .map_or(item.title, |(_, rest)| rest);
      sidebar = sidebar.child(
        Button::new(("showcase-demo", index))
          .label(label)
          .w_full()
          .compact()
          .when(selected, |this| this.primary())
          .when(!selected, |this| this.ghost())
          .on_click(cx.listener(move |view, _, _, cx| {
            let report = view.current_report().to_string();
            if !report.starts_with("====") {
              view.run_one(index, cx);
            } else {
              view.active = index;
              view.show_all = false;
              view.status = format!("{} · cached output", DEMOS[index].name);
              cx.notify();
            }
          })),
      );
    }

    sidebar = sidebar.child(
      div()
        .mt_3()
        .p_2()
        .border_t_1()
        .border_color(border)
        .text_xs()
        .text_color(muted_fg)
        .child("Select a demo, then run it or inspect its sources."),
    );

    let tabs = h_flex()
      .gap_2()
      .child(
        Button::new("pane-output")
          .label("Output")
          .compact()
          .when(matches!(self.pane, Pane::Output), |b| b.primary())
          .when(!matches!(self.pane, Pane::Output), |b| b.ghost())
          .on_click(cx.listener(|view, _, _, cx| {
            view.pane = Pane::Output;
            cx.notify();
          })),
      )
      .child(
        Button::new("pane-ts")
          .label("TypeScript")
          .compact()
          .when(matches!(self.pane, Pane::TypeScript), |b| b.primary())
          .when(!matches!(self.pane, Pane::TypeScript), |b| b.ghost())
          .on_click(cx.listener(|view, _, _, cx| {
            view.pane = Pane::TypeScript;
            cx.notify();
          })),
      )
      .child(
        Button::new("pane-rust")
          .label("Rust driver")
          .compact()
          .when(matches!(self.pane, Pane::Rust), |b| b.primary())
          .when(!matches!(self.pane, Pane::Rust), |b| b.ghost())
          .on_click(cx.listener(|view, _, _, cx| {
            view.pane = Pane::Rust;
            cx.notify();
          })),
      );

    let output_panel = v_flex()
      .id("showcase-output")
      .flex_1()
      .min_h_0()
      .overflow_y_scroll()
      .rounded_lg()
      .border_1()
      .border_color(border)
      .bg(bg)
      .p_3()
      .child(lines);

    let content = v_flex()
      .flex_1()
      .min_w_0()
      .h_full()
      .p_4()
      .gap_3()
      .child(
        h_flex()
          .gap_3()
          .items_center()
          .child(
            div()
              .text_lg()
              .font_weight(FontWeight::SEMIBOLD)
              .child(if self.show_all { "All demos" } else { title }),
          )
          .child(div().flex_1())
          .child(tabs),
      )
      .child(
        div()
          .text_xs()
          .text_color(muted_fg)
          .child(format!("{body_label} · {}", self.status)),
      )
      .child(output_panel)
      .child(
        div()
          .text_xs()
          .text_color(muted_fg)
          .child("cargo run -- <demo> prints the same report in the terminal"),
      );

    let header = h_flex()
      .gap_3()
      .items_center()
      .px_4()
      .py_3()
      .border_b_1()
      .border_color(border)
      .child(
        div()
          .text_lg()
          .font_weight(FontWeight::BOLD)
          .child("nshs Showcase"),
      )
      .child(
        div()
          .text_xs()
          .text_color(muted_fg)
          .child("compile · type-check · JIT / interpret · host bridge · stdlib"),
      )
      .child(div().flex_1())
      .child(
        Button::new("run-selected")
          .label(format!("Run {}", demo.name))
          .primary()
          .on_click(cx.listener(move |view, _, _, cx| view.run_one(active, cx))),
      )
      .child(
        Button::new("run-all")
          .label("Run all")
          .on_click(cx.listener(|view, _, _, cx| view.run_all(cx))),
      )
      .child(
        Button::new("toggle-theme")
          .label(if dark { "Light" } else { "Dark" })
          .on_click(|_, window, cx| {
            let mode = if cx.theme().mode.is_dark() {
              ThemeMode::Light
            } else {
              ThemeMode::Dark
            };
            Theme::change(mode, Some(window), cx);
          }),
      );

    v_flex()
      .size_full()
      .bg(bg)
      .text_color(fg)
      .child(header)
      .child(h_flex().flex_1().min_h_0().child(sidebar).child(content))
      .into_any_element()
  }
}

pub fn run() {
  gpui_kit::application()
    .with_assets(Assets)
    .run(|cx: &mut App| {
      gpui_kit::init(cx);
      cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
          cx.quit();
        }
      })
      .detach();

      let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(
          None,
          size(px(1280.0), px(820.0)),
          cx,
        )),
        window_min_size: Some(size(px(960.0), px(620.0))),
        titlebar: Some(TitlebarOptions {
          title: Some("nshs Showcase · TypeScript runtime in Rust".into()),
          ..Default::default()
        }),
        inactive_frame_interval: None,
        ..Default::default()
      };
      gpui_kit::open_window(options, cx, |_window, cx| cx.new(NshsShowcase::new))
        .detach_and_log_err(cx);
    });
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn source_tabs_point_to_existing_files() {
    for demo in DEMOS {
      let (ts, rust) = NshsShowcase::source_files(demo.name);
      let rust_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rust);
      assert!(rust_path.is_file(), "missing {}", rust_path.display());
      if let Some(file) = ts {
        let ts_path = std::path::Path::new(crate::TS_DIR).join(file);
        assert!(ts_path.is_file(), "missing {}", ts_path.display());
      }
    }
  }
}
