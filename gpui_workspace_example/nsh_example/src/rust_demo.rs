use gpui::{prelude::FluentBuilder, *};
use gpui_kit::{
  assets::Assets,
  component::{
    ActiveTheme, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    h_flex,
    resizable::{h_resizable, resizable_panel},
    v_flex,
  },
};
use nsh::{App as NshApp, AppOptions, AppView};

use crate::{counter, theme};

struct Shell {
  panes: [Option<Entity<AppView>>; 2],
  single_pane: bool,
  _theme: Subscription,
}

impl Shell {
  fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let subscription = cx.observe_global::<Theme>(|this: &mut Self, cx| {
      for view in this.panes.iter().flatten() {
        theme::apply(view, cx);
      }
      cx.notify();
    });
    Self {
      panes: [
        Some(Self::open_pane(0, window, cx)),
        Some(Self::open_pane(1, window, cx)),
      ],
      single_pane: false,
      _theme: subscription,
    }
  }

  fn open_pane(index: usize, window: &mut Window, cx: &mut App) -> Entity<AppView> {
    let options = AppOptions {
      app_id: format!("com.example.nsh-gpui.pane-{index}"),
      ..Default::default()
    };
    let view = cx.new(|cx| AppView::new(options, window, cx));
    theme::apply(&view, cx);
    view.update(cx, |view, _| {
      view.on_error(|message| log::error!("NSH: {message}"));
      view.load(NshApp::Rust(nsh::Root::of::<counter::Counter>()));
    });
    view
  }

  fn toggle_pane(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    if self.panes[index].take().is_none() {
      self.panes[index] = Some(Self::open_pane(index, window, cx));
    }
    cx.notify();
  }

  fn pane(&self, index: usize, cx: &Context<Self>) -> impl IntoElement {
    let open = self.panes[index].is_some();
    v_flex()
      .size_full()
      .overflow_hidden()
      .border_1()
      .border_color(cx.theme().border)
      .rounded_lg()
      .child(
        h_flex()
          .px_4()
          .py_3()
          .gap_3()
          .border_b_1()
          .border_color(cx.theme().border)
          .child(format!("NSH Panel {}", index + 1))
          .child(div().flex_1())
          .child(
            Button::new(("toggle-pane", index))
              .label(if open { "Close" } else { "Reopen" })
              .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_pane(index, window, cx);
              })),
          ),
      )
      .child(
        div()
          .flex_1()
          .min_h_0()
          .size_full()
          .when_some(self.panes[index].clone(), |panel, view| panel.child(view))
          .when(!open, |panel| {
            panel.flex().items_center().justify_center().child(
              div()
                .text_color(cx.theme().muted_foreground)
                .child("Engine stopped. Reopen to start a new counter."),
            )
          }),
      )
  }
}

impl Render for Shell {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let dark = cx.theme().mode.is_dark();
    let content = if self.single_pane {
      self.pane(0, cx).into_any_element()
    } else {
      h_resizable("nsh-panels")
        .child(resizable_panel().child(div().size_full().pr_2().child(self.pane(0, cx))))
        .child(resizable_panel().child(div().size_full().pl_2().child(self.pane(1, cx))))
        .into_any_element()
    };

    v_flex()
      .size_full()
      .bg(cx.theme().background)
      .text_color(cx.theme().foreground)
      .child(
        h_flex()
          .gap_3()
          .p_4()
          .border_b_1()
          .border_color(cx.theme().border)
          .child(div().text_lg().child("GPUI + GPUI Kit + NSH"))
          .child(div().flex_1())
          .child(
            Button::new("layout")
              .label(if self.single_pane {
                "Split view"
              } else {
                "Single view"
              })
              .on_click(cx.listener(|this, _, _, cx| {
                this.single_pane = !this.single_pane;
                cx.notify();
              })),
          )
          .child(
            Button::new("theme")
              .primary()
              .label(if dark { "Light theme" } else { "Dark theme" })
              .on_click(|_, window, cx| {
                let mode = if cx.theme().mode.is_dark() {
                  ThemeMode::Light
                } else {
                  ThemeMode::Dark
                };
                Theme::change(mode, Some(window), cx);
              }),
          ),
      )
      .child(
        h_flex()
          .flex_1()
          .min_h_0()
          .child(
            v_flex()
              .w(px(220.0))
              .h_full()
              .p_4()
              .gap_4()
              .border_r_1()
              .border_color(cx.theme().border)
              .child("Rust embedding demo")
              .child(
                div()
                  .text_sm()
                  .text_color(cx.theme().muted_foreground)
                  .child(
                    "GPUI Kit owns the window and toolbar. Each NSH panel runs its own Rust \
                     component and reactive state.",
                  ),
              )
              .child(
                Button::new("restart")
                  .label("Restart both panels")
                  .on_click(cx.listener(|this, _, window, cx| {
                    this.panes = [None, None];
                    this.panes = [
                      Some(Self::open_pane(0, window, cx)),
                      Some(Self::open_pane(1, window, cx)),
                    ];
                    cx.notify();
                  })),
              )
              .child(div().flex_1())
              .child(
                div()
                  .text_xs()
                  .text_color(cx.theme().muted_foreground)
                  .child(
                    "All dependencies come from crates.io. Drag the divider to resize the panels.",
                  ),
              ),
          )
          .child(div().flex_1().min_w_0().h_full().p_4().child(content)),
      )
  }
}

pub fn run() {
  env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
  gpui_kit::application().with_assets(Assets).run(|cx| {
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
        size(px(1180.0), px(760.0)),
        cx,
      )),
      window_min_size: Some(size(px(960.0), px(600.0))),
      titlebar: Some(TitlebarOptions {
        title: Some("GPUI Kit + NSH · Rust".into()),
        ..Default::default()
      }),
      inactive_frame_interval: None,
      ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, |window, cx| {
      cx.new(|cx| Shell::new(window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
      Ok(_) => cx.update(|cx| cx.activate(true)),
      Err(error) => {
        log::error!("cannot open window: {error}");
        cx.update(|cx| cx.quit());
      }
    })
    .detach();
  });
}
