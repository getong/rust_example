use std::{cell::Cell, rc::Rc};

use gpui_kit::{
  AnyElement, App, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
  ParentElement, Styled, TextRun, Window,
  component::{ActiveTheme, switch::Switch},
  div, px,
};
use nsh::{ComponentContext, NativeComponent};
use serde_json::{Value, json};

pub const NAME: &str = "host.switch";

pub struct HostSwitch {
  cx: ComponentContext,
  label: String,
  checked: Rc<Cell<bool>>,
  reported: (f32, f32),
  focus: Option<FocusHandle>,
}

const TRACK: (f32, f32) = (36.0, 20.0);
const GAP: f32 = 8.0;
const BORDER: f32 = 1.0;

impl HostSwitch {
  pub fn make(cx: ComponentContext) -> Box<dyn NativeComponent> {
    Box::new(HostSwitch {
      cx,
      label: String::new(),
      checked: Rc::default(),
      reported: (0.0, 0.0),
      focus: None,
    })
  }
}

impl NativeComponent for HostSwitch {
  fn render(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let font_size = cx.theme().font_size;
    let run = TextRun {
      len: self.label.len(),
      font: window.text_style().font(),
      color: cx.theme().foreground,
      background_color: None,
      underline: None,
      strikethrough: None,
    };
    let label = window
      .text_system()
      .shape_line(self.label.clone().into(), font_size, &[run], None);
    let line_height = f32::from(window.line_height().max(px(TRACK.1)));
    let mut wanted = (
      (TRACK.0 + GAP + f32::from(label.width) + 2.0 * BORDER).ceil(),
      (line_height + 2.0 * BORDER).ceil(),
    );
    if crate::layers::shown(cx) {
      let frame = 2.0 * crate::layers::WIDGET_BORDER;
      wanted = (
        wanted.0 + crate::layers::WIDGET_TAG + frame,
        wanted.1 + frame,
      );
    }
    if wanted != self.reported {
      self.reported = wanted;
      self.cx.set_size(wanted.0, wanted.1);
    }
    let focus = self.focus.get_or_insert_with(|| cx.focus_handle()).clone();
    let set = {
      let (ncx, checked) = (self.cx.clone(), self.checked.clone());
      move |value: bool| {
        checked.set(value);
        ncx.emit("change", json!({ "checked": value }));
        ncx.redraw();
      }
    };
    let toggle = {
      let (set, checked) = (set.clone(), self.checked.clone());
      move |event: &KeyDownEvent, _: &mut Window, _: &mut App| {
        if matches!(event.keystroke.key.as_str(), "space" | "enter") {
          set(!checked.get());
        }
      }
    };
    let ring = cx.theme().ring;
    let radius = cx.theme().radius;
    let click_focus = focus.clone();
    let switch = div()
      .size_full()
      .rounded(radius)
      .track_focus(&focus)
      .border_1()
      .border_color(gpui_kit::transparent_black())
      .focus(move |style| style.border_color(ring))
      .on_key_down(toggle)
      .on_mouse_down(MouseButton::Left, move |_, window, cx| {
        window.focus(&click_focus, cx);
      })
      .child(
        Switch::new("host-switch")
          .checked(self.checked.get())
          .label(self.label.clone())
          .tab_stop(false)
          .on_change(move |value: &bool, _, _| set(*value)),
      );
    Some(crate::layers::widget_frame(switch, cx).into_any_element())
  }

  fn focus_handle(&self) -> Option<FocusHandle> {
    self.focus.clone()
  }

  fn set_prop(&mut self, name: &str, value: Option<&Value>, _window: &mut Window, _cx: &mut App) {
    match name {
      "label" => self.label = value.and_then(Value::as_str).unwrap_or("").to_owned(),
      "checked" => self
        .checked
        .set(value.and_then(Value::as_bool).unwrap_or(false)),
      _ => {}
    }
  }
}
