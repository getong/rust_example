//! 用 topcoat 实现的最小服务端渲染页面。
//!
//! 运行: cargo run -p axum_vs_topcoat_example --bin topcoat_app
//! 然后使用 pq_client 访问 https://localhost:3000。
//! 监听地址可用 HOST / PORT 环境变量覆盖（默认 127.0.0.1:3000）。

use axum_vs_topcoat_example::tls;
use topcoat::{
  Result,
  context::Cx,
  router::{Router, RouterBuilderDiscoverExt, page, tower::TowerService},
  view::{View, component, view},
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
  let topcoat = TowerService::new(Router::builder().discover().build());
  let app = axum::Router::new().fallback_service(topcoat);
  tls::serve("topcoat_app", app).await
}

#[page("/")]
async fn home(cx: &Cx) -> Result<impl View> {
  Ok(view! {
    <!DOCTYPE html>
    <html>
      <head>
        <meta charset="utf-8">
        <title>"Axum vs Topcoat"</title>
      </head>
      <body>
        hello(name: "World")
        <p>"This page is rendered by " <strong>"topcoat"</strong> "."</p>
        <p>"HTML is written with the type-checked " <code>"view!"</code> " macro."</p>
      </body>
    </html>
  })
}

#[component]
async fn hello(cx: &Cx, name: &str) -> Result<impl View> {
  Ok(view! { <h1>"Hello, " (name) "!"</h1> })
}
