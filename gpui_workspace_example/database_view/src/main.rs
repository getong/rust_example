mod ui;

use anyhow::{Context as _, Result};
use gpui::{App, AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, px, size};
use tokio::runtime::Runtime;

fn main() -> Result<()> {
  let runtime = Runtime::new().context("创建 Tokio 运行时失败")?;
  let handle = runtime.handle().clone();
  gpui_kit::application()
    .with_assets(gpui_kit::assets::Assets)
    .run(move |cx: &mut App| {
      gpui_kit::init(cx);
      gpui_router::init(cx);
      cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
          cx.quit();
        }
      })
      .detach();
      let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
          None,
          size(px(1280.), px(820.)),
          cx,
        ))),
        window_min_size: Some(size(px(880.), px(600.))),
        ..Default::default()
      };
      gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("Tantivy 数据浏览器");
        cx.activate(true);
        cx.new(|cx| ui::DatabaseView::new(handle, window, cx))
      })
      .detach_and_log_err(cx);
    });
  runtime.shutdown_timeout(std::time::Duration::from_secs(2));
  Ok(())
}
