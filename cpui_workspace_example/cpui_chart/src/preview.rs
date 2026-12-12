use std::{
  fs::File,
  io::{BufWriter, Write},
  path::Path,
};

use cpui::{Context, Offscreen};

use crate::{app::Dashboard, theme};

pub(crate) fn run(arguments: &[String]) -> Result<(), Box<dyn std::error::Error>> {
  if arguments.len() == 1 && matches!(arguments[0].as_str(), "--help" | "-h") {
    println!("cargo run -- [--snapshot <image.ppm> [--dark] [--narrow]]");
    return Ok(());
  }
  if arguments.len() < 2
    || arguments[0] != "--snapshot"
    || arguments[2 ..]
      .iter()
      .any(|value| !matches!(value.as_str(), "--dark" | "--narrow"))
  {
    return Err(std::io::Error::other("用法: --snapshot <image.ppm> [--dark] [--narrow]").into());
  }
  let dark = arguments.iter().skip(2).any(|value| value == "--dark");
  let narrow = arguments.iter().skip(2).any(|value| value == "--narrow");
  let (width, height) = if narrow {
    (760.0, 4300.0)
  } else {
    (1440.0, 2440.0)
  };
  let mut target = Offscreen::new(width, height, 1.0)?;
  let mut context = Context::new(if dark { theme::dark() } else { theme::light() });
  let mut app = Dashboard::default();
  app.dark = dark;
  for _ in 0 .. 5 {
    context.frame(&mut target, &mut app);
  }
  let snapshot = target.snapshot();
  let mut output = BufWriter::new(File::create(Path::new(&arguments[1]))?);
  writeln!(output, "P6\n{} {}\n255", snapshot.width, snapshot.height)?;
  for &pixel in &snapshot.pixels {
    output.write_all(&[(pixel >> 16) as u8, (pixel >> 8) as u8, pixel as u8])?;
  }
  output.flush()?;
  println!(
    "已生成 {} ({} × {})",
    arguments[1], snapshot.width, snapshot.height
  );
  Ok(())
}
