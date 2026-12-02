//! 用 axum 实现的最小服务端渲染页面。
//!
//! 运行: cargo run -p axum_vs_topcoat_example --bin axum_app
//! 然后使用 pq_client 访问 https://localhost:3000。

use axum::{Router, response::Html, routing::get};
use axum_vs_topcoat_example::tls;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
  let app = Router::new().route("/", get(home));
  tls::serve("axum_app", app).await
}

async fn home() -> Html<&'static str> {
  Html(PAGE)
}

const PAGE: &str = r#"<!DOCTYPE html>
<html>
  <head>
    <meta charset="utf-8">
    <title>Axum vs Topcoat</title>
  </head>
  <body>
    <h1>Hello, world!</h1>
    <p>This page is rendered by <strong>axum</strong>.</p>
    <p>HTML is written by hand (or by a template engine you add yourself).</p>
  </body>
</html>
"#;
