use std::{rc::Rc, time::Duration};

use gpui::{prelude::FluentBuilder, *};
use gpui_animation::prelude::*;

#[derive(IntoElement)]
struct Button {
  id: ElementId,
  style: StyleRefinement,
  children: Vec<AnyElement>,
  on_hover: Option<Rc<dyn Fn(&bool, &mut Window, &mut App) + 'static>>,
  on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
  selected: bool,
  disabled: bool,
  accent: bool,
}

impl Styled for Button {
  fn style(&mut self) -> &mut StyleRefinement {
    &mut self.style
  }
}

impl ParentElement for Button {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.children.extend(elements);
  }
}

impl Button {
  pub fn new(id: impl Into<ElementId>) -> Self {
    Self {
      id: id.into(),
      style: Default::default(),
      children: Default::default(),
      on_hover: None,
      on_click: None,
      selected: false,
      disabled: false,
      accent: false,
    }
  }

  #[allow(dead_code)]
  pub fn on_hover(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
    self.on_hover = Some(Rc::new(f));
    self
  }

  pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
    self.on_click = Some(Rc::new(f));
    self
  }

  pub fn selected(mut self, selected: bool) -> Self {
    self.selected = selected;
    self
  }

  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }

  pub fn accent(mut self, accent: bool) -> Self {
    self.accent = accent;
    self
  }
}

impl RenderOnce for Button {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    let (rest_bg, hover_bg, click_bg, rest_border, hover_border) = if self.accent {
      (
        rgb(0x2563eb),
        rgb(0x3b82f6),
        rgb(0x1d4ed8),
        rgb(0x3b82f6),
        rgb(0x60a5fa),
      )
    } else {
      (
        rgb(0x161922),
        rgb(0x212634),
        rgb(0x2b3245),
        rgb(0x2a3040),
        rgb(0x475569),
      )
    };
    let selected_bg = rgb(0x1e293b);
    let selected_border = rgb(0x38bdf8);

    let mut root = div()
      .id(self.id.clone())
      .relative()
      .flex()
      .items_center()
      .justify_center()
      .w(px(220.0))
      .h(px(40.0))
      .px_4()
      .rounded(px(10.0))
      .border_1()
      .border_color(rest_border)
      .bg(rest_bg)
      .text_sm()
      .font_weight(FontWeight::MEDIUM)
      .cursor_pointer();

    root.style().refine(&self.style);

    root
      .children(self.children)
      .with_transition(self.id)
      .when_else(
        self.disabled,
        |this| {
          this
            .bg(rgb(0x14161c))
            .border_color(rgb(0x20242f))
            .text_color(rgb(0x525866))
            .cursor_not_allowed()
        },
        |this| {
          let selected = self.selected;
          this
            .when_some(self.on_hover, |this, on_hover| {
              this.on_hover(move |h, w, a| (on_hover)(h, w, a))
            })
            .when_some(self.on_click, |this, on_click| {
              this.on_click(move |e, w, a| (on_click)(e, w, a))
            })
            .transition_when_else(
              selected,
              Duration::from_millis(220),
              EaseOutCubic,
              move |this| this.bg(selected_bg).border_color(selected_border),
              move |this| this.bg(rest_bg).border_color(rest_border),
            )
            .transition_on_hover(
              Duration::from_millis(160),
              Spring::snappy(),
              move |hovered, this| {
                if *hovered {
                  this
                    .bg(hover_bg)
                    .border_color(if selected {
                      selected_border
                    } else {
                      hover_border
                    })
                    .translate_y(px(-2.0))
                } else {
                  this.translate_y(px(0.0))
                }
              },
            )
            .transition_on_click(Duration::from_millis(110), EaseOutQuad, move |_, this| {
              this.bg(click_bg).translate_y(px(1.0))
            })
        },
      )
  }
}

struct ButtonShowcase {
  active_idx: usize,
  clicks: usize,
}

impl Render for ButtonShowcase {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let active_idx = self.active_idx;

    div()
      .flex()
      .flex_col()
      .size_full()
      .justify_center()
      .items_center()
      .gap_5()
      .bg(rgb(0x0b0d12))
      .text_color(rgb(0xe2e8f0))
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
              .child("Interactive Button Gallery"),
          )
          .child(div().text_xs().text_color(rgb(0x64748b)).child(format!(
            "Hover to lift with Spring::snappy() · Click to select ({} clicks)",
            self.clicks
          ))),
      )
      .child(
        div()
          .flex()
          .flex_col()
          .gap_3()
          .p_6()
          .rounded(px(14.0))
          .bg(rgb(0x10131b))
          .border_1()
          .border_color(rgb(0x1e2433))
          .child(
            Button::new("btn-primary")
              .accent(true)
              .child("Primary Action")
              .text_color(rgb(0xffffff))
              .on_click(cx.listener(|this, _, _, cx| {
                this.clicks += 1;
                cx.notify();
              })),
          )
          .child(
            Button::new("btn-select-0")
              .selected(active_idx == 0)
              .child(if active_idx == 0 {
                "● Mode A (Selected)"
              } else {
                "Mode A"
              })
              .on_click(cx.listener(|this, _, _, cx| {
                this.active_idx = 0;
                this.clicks += 1;
                cx.notify();
              })),
          )
          .child(
            Button::new("btn-select-1")
              .selected(active_idx == 1)
              .child(if active_idx == 1 {
                "● Mode B (Selected)"
              } else {
                "Mode B"
              })
              .on_click(cx.listener(|this, _, _, cx| {
                this.active_idx = 1;
                this.clicks += 1;
                cx.notify();
              })),
          )
          .child(Button::new("btn-disabled").disabled(true).child("Disabled")),
      )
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
        cx.new(|_| ButtonShowcase {
          active_idx: 0,
          clicks: 0,
        })
      },
    )
    .detach();
  });
}
