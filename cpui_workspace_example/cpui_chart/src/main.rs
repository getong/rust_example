mod app;
mod charts;
mod data;
mod preview;
mod theme;
mod widgets;

use app::Dashboard;
use cpui::{Appearance, Options};

fn main() -> Result<(), Box<dyn std::error::Error>> {
  let arguments: Vec<String> = std::env::args().skip(1).collect();
  if !arguments.is_empty() {
    return preview::run(&arguments);
  }

  let options = Options::new("观数 · CPUI Chart Studio")
    .size(1440, 1000)
    .min_size(680, 600)
    .appearance(Appearance::Light)
    .themes(theme::light(), theme::dark());
  cpui::run(options, Dashboard::default())?;
  Ok(())
}
