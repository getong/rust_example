#![forbid(unsafe_code)]

mod app;
mod data;
mod theme;
mod widgets;

use app::Dashboard;
use rune::AppSpec;

fn main() {
  rune::run(AppSpec::<Dashboard> {
    min_size: Some((880.0, 760.0)),
    scenes: &[
      ("dark", |state| state.dark = true),
      ("week", |state| state.set_period(data::Period::Week)),
      ("filtered", |state| {
        state.channel = Some(0);
        state.rebuild();
      }),
      ("empty", |state| {
        state.search = rune::TextEdit::new("没有匹配的数据");
        state.rebuild();
      }),
    ],
    ..AppSpec::new(
      "观数 · Rune Data Studio",
      (1280.0, 900.0),
      Dashboard::default,
      app::view,
    )
  });
}
