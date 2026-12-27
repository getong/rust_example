#![recursion_limit = "256"]

mod ui;

use std::sync::Arc;

use anyhow::{Context as _, Result};
use database_view::{
  fjall_catalog::FjallCatalog, kv_catalog::KvCatalog, rocks_catalog::RocksCatalog,
  sqlx_catalog::SqlxCatalog, turso_catalog::TursoCatalog,
};
use gpui::{App, AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, px, size};
use tokio::{runtime::Runtime, sync::OnceCell};

fn main() -> Result<()> {
  let runtime = Runtime::new().context("创建 Tokio 运行时失败")?;
  let handle = runtime.handle().clone();
  let kv_store = Arc::new(OnceCell::<Arc<KvCatalog>>::new());
  let app_store = kv_store.clone();
  let app_rocks_store = Arc::new(OnceCell::<Arc<RocksCatalog>>::new());
  let app_turso_store = Arc::new(OnceCell::<Arc<TursoCatalog>>::new());
  let app_sqlx_store = Arc::new(OnceCell::<Arc<SqlxCatalog>>::new());
  let app_fjall_store = Arc::new(OnceCell::<Arc<FjallCatalog>>::new());
  gpui_kit::application()
    .with_assets(gpui_kit::assets::Assets)
    .run(move |cx: &mut App| {
      gpui_kit::init(cx);
      gpui_router::init(cx);
      let shutdown_store = app_store.clone();
      let shutdown_rocks_store = app_rocks_store.clone();
      let shutdown_turso_store = app_turso_store.clone();
      let shutdown_sqlx_store = app_sqlx_store.clone();
      let shutdown_fjall_store = app_fjall_store.clone();
      let shutdown_runtime = handle.clone();
      cx.on_app_quit(move |_| {
        let surreal_task = shutdown_store.get().map(|store| {
          let store = store.clone();
          shutdown_runtime.spawn(async move { store.close().await })
        });
        let rocks_task = shutdown_rocks_store.get().map(|store| {
          let store = store.clone();
          shutdown_runtime.spawn_blocking(move || store.close())
        });
        let turso_task = shutdown_turso_store.get().map(|store| {
          let store = store.clone();
          shutdown_runtime.spawn(async move { store.close().await })
        });
        let sqlx_task = shutdown_sqlx_store.get().map(|store| {
          let store = store.clone();
          shutdown_runtime.spawn(async move { store.close().await })
        });
        let fjall_task = shutdown_fjall_store.get().map(|store| {
          let store = store.clone();
          shutdown_runtime.spawn_blocking(move || store.close())
        });
        async move {
          for (name, task) in [
            ("SurrealKV", surreal_task),
            ("RocksDB", rocks_task),
            ("Turso", turso_task),
            ("SQLx / SQLite", sqlx_task),
            ("Fjall", fjall_task),
          ] {
            if let Some(task) = task {
              match task.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => eprintln!("{error:#}"),
                Err(error) => eprintln!("{name} 关闭任务失败：{error}"),
              }
            }
          }
        }
      })
      .detach();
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
        window
          .set_window_title("数据库浏览器 · Tantivy / SurrealKV / RocksDB / Turso / SQLx / Fjall");
        cx.activate(true);
        cx.new(|cx| {
          ui::DatabaseView::new(
            handle,
            app_store,
            app_rocks_store,
            app_turso_store,
            app_sqlx_store,
            app_fjall_store,
            window,
            cx,
          )
        })
      })
      .detach_and_log_err(cx);
    });
  runtime.shutdown_timeout(std::time::Duration::from_secs(2));
  Ok(())
}
