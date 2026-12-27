use nsh_core::prelude::*;

fn token(name: &str) -> AdaptiveColor {
  tokens().color(name).unwrap_or_default()
}

fn action(label: &'static str, pressed: impl Fn(&()) + 'static) -> impl IntoElement {
  nsh_base::button()
    .px_4()
    .py_3()
    .rounded(px(8.0))
    .bg(|| token("primary"))
    .text_color(|| token("primary-foreground"))
    .on_press(pressed)
    .child(text(label))
}

#[component]
pub fn Counter() -> impl IntoElement {
  let count = signal(0_i32);
  view()
    .flex_1()
    .p_6()
    .gap_4()
    .bg(|| token("background"))
    .child(
      text("NSH Rust component")
        .text_size(px(24.0))
        .font_weight(FontWeight::BOLD)
        .text_color(|| token("foreground")),
    )
    .child(
      text("This UI is rendered by NSH inside a GPUI view.")
        .text_size(px(14.0))
        .text_color(|| token("muted-foreground")),
    )
    .child(
      view()
        .p_6()
        .gap_3()
        .rounded(px(12.0))
        .border_1()
        .border_color(|| token("border"))
        .bg(|| token("card"))
        .child(text("Independent reactive counter").text_color(|| token("card-foreground")))
        .child(
          text(move || count.get().to_string())
            .text_size(px(56.0))
            .font_weight(FontWeight::BOLD)
            .text_color(|| token("primary")),
        )
        .child(
          view()
            .flex_row()
            .gap_3()
            .child(action("−1", move |_| {
              count.update(|value| *value = value.saturating_sub(1))
            }))
            .child(action("+1", move |_| {
              count.update(|value| *value = value.saturating_add(1))
            }))
            .child(action("Reset", move |_| count.set(0))),
        ),
    )
    .child(
      text(
        "Change the host theme: this panel follows automatically. Closing and reopening starts a \
         new engine.",
      )
      .text_size(px(13.0))
      .text_color(|| token("muted-foreground")),
    )
}
