use std::{fs, io};

use axum::{
  Router as AxumRouter,
  body::{Body, to_bytes},
  http::{Method, Request, StatusCode},
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use topcoat::{
  Result,
  asset::{Asset, AssetBundle, asset},
  context::{Cx, context, try_context},
  router::{
    Slot,
    content::Form,
    error::{bad_request, not_found, see_other},
    layout, page, path_param, query_params,
    request::uri,
  },
  runtime::{Event, link, shard, signal},
  view::{View, component, view},
};
use topcoat_asset::{Bundler, BundlerConfig};
use tower::ServiceExt;

use crate::{User, UserInput};

const STYLES: Asset = asset!("./styles.css");
const APP_SCRIPT: Asset = asset!("{out_dir}/app.js", rename: "atelier");

pub struct ApiClient(pub AxumRouter);

struct PageTitle(&'static str);

struct ApiReply {
  status: StatusCode,
  body: Value,
}

impl ApiReply {
  fn message(&self) -> String {
    self
      .body
      .get("error")
      .and_then(Value::as_str)
      .unwrap_or("请求未完成，请检查输入后重试。")
      .to_owned()
  }
}

pub fn load_assets() -> io::Result<AssetBundle> {
  if let Some(asset_directory) = std::env::var_os("TOPCOAT_ASSET_DIR") {
    return AssetBundle::load_dir(asset_directory);
  }
  let executable = std::env::current_exe()?;
  let asset_directory = executable.with_file_name("topcoat-use-axum-assets");
  Bundler::new(&BundlerConfig::new().cache_dir(asset_directory.join(".cache")))
    .bundle(&fs::read(executable)?, &asset_directory)
    .map_err(io::Error::other)?;
  AssetBundle::load_dir(asset_directory)
}

async fn call_api(
  cx: &Cx,
  method: Method,
  path: &str,
  input: Option<&UserInput>,
) -> Result<ApiReply> {
  let body = match input {
    Some(input) => Body::from(serde_json::to_vec(input)?),
    None => Body::empty(),
  };
  let request = Request::builder()
    .method(method)
    .uri(path)
    .header("content-type", "application/json")
    .body(body)?;
  let response = context::<ApiClient>(cx)
    .0
    .clone()
    .oneshot(request)
    .await
    .unwrap_or_else(|never| match never {});
  let status = response.status();
  let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024).await?;
  let body = if bytes.is_empty() {
    Value::Null
  } else {
    serde_json::from_slice(&bytes)?
  };
  Ok(ApiReply { status, body })
}

async fn read_api<T: DeserializeOwned>(cx: &Cx, path: &str) -> Result<T> {
  let reply = call_api(cx, Method::GET, path, None).await?;
  if reply.status == StatusCode::NOT_FOUND {
    return Err(not_found().into());
  }
  if !reply.status.is_success() {
    return Err(io::Error::other(reply.message()).into());
  }
  Ok(serde_json::from_value(reply.body)?)
}

path_param!(user_id: u64 else not_found);

#[query_params(error = bad_request)]
struct DirectoryQuery {
  q: Option<String>,
  notice: Option<String>,
}

#[layout("/")]
async fn document(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
  let title = try_context::<PageTitle>(cx).map_or("用户工作台", |title| title.0);
  let path = uri(cx).path().to_owned();
  Ok(view! {
    <!DOCTYPE html>
    <html lang="zh-CN">
      <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <meta name="color-scheme" content="light">
        <title>(title) " · Atelier"</title>
        <link rel="stylesheet" href=(STYLES)>
        if path != "/react" && !path.starts_with("/react/") { topcoat::runtime::script() }
        <script type="module" src=(APP_SCRIPT)></script>
      </head>
      <body>
        <a class="skip-link" href="#main">"跳转到内容"</a>
        <aside class="sidebar">
          <a class="brand" href="/"><span class="brand-mark">"a."</span> "Atelier"</a>
          <p class="sidebar-label">"WORKSPACE"</p>
          <nav aria-label="主导航">
            <a href="/" data-topcoat-link="intent" aria-current=(if path == "/" { Some("page") } else { None })>
              <span>"01"</span> "工作台概览"
            </a>
            <a href="/users" data-topcoat-link="intent" aria-current=(if path.starts_with("/users") { Some("page") } else { None })>
              <span>"02"</span> "用户管理"
            </a>
            <a href="/guide" data-topcoat-link="intent" aria-current=(if path == "/guide" { Some("page") } else { None })>
              <span>"03"</span> "功能与接口"
            </a>
            <a href="/react" data-topcoat-link="never" aria-current=(if path == "/react" || path.starts_with("/react/") { Some("page") } else { None })>
              <span>"04"</span> "React 工作区"
            </a>
          </nav>
          <div class="sidebar-note">
            <span class="status-dot"></span> "本地演示工作区"
            <p>"数据保存在内存中，重启后清空。"</p>
          </div>
        </aside>
        <div class="app-shell">
          <header class="topbar"><span>"工作空间 / 用户中心"</span><div class="topbar-right"><span class="live-clock" data-live-clock="">"--:--:--"</span><span class="workspace-badge">"DEMO"</span></div></header>
          <main id="main" tabindex="-1">(slot)</main>
          <footer>"Rendered with Topcoat" <span>"·"</span> "Powered by Axum"</footer>
        </div>
        <div id="toast-region" class="toast-region" aria-live="polite" aria-atomic="true"></div>
      </body>
    </html>
  })
}

#[layout("/users")]
async fn users_layout(cx: &Cx, slot: Slot<'_>) -> Result<impl View> {
  Ok(view! {
    <div class="breadcrumb">link(href: "/", "工作台") <span>"/"</span> link(href: "/users", "用户管理")</div>
    (slot)
  })
}

#[component]
async fn page_heading(cx: &Cx, eyebrow: &str, title: &str, description: &str) -> Result<impl View> {
  Ok(view! {
    <div class="page-heading">
      <p class="eyebrow">(eyebrow)</p>
      <h1>(title)</h1>
      <p class="description">(description)</p>
    </div>
  })
}

#[component]
async fn metric(cx: &Cx, label: &str, value: usize, description: &str) -> Result<impl View> {
  Ok(view! {
    <article class="metric"><p>(label)</p><strong data-countup=(value.to_string())>(value)</strong><span>(description)</span></article>
  })
}

#[page("/", with(PageTitle("工作台概览")))]
async fn dashboard(cx: &Cx) -> Result<impl View> {
  let users: Vec<User> = read_api(cx, "/users").await?;
  let total = users.len();
  let latest = users.into_iter().rev().take(5).collect();
  Ok(view! {
    <div class="heading-row">
      page_heading(eyebrow: "YOUR PEOPLE, IN ONE PLACE", title: "让每一次连接，都有迹可循。", description: "从一位新用户开始，在这里管理你的用户资料。")
      <a class="button primary" href="/users/new" data-topcoat-link="intent">"＋ 新建用户"</a>
    </div>
    <div class="metrics">
      metric(label: "用户总数", value: total, description: "来自当前工作区的实时数据")
      metric(label: "可用管理操作", value: 4, description: "新增、查看、编辑与删除")
      metric(label: "已连接接口", value: 5, description: "页面与 JSON API 使用同一套逻辑")
    </div>
    <section class="welcome-card">
      <div><span class="eyebrow">"A SPACE FOR YOUR PEOPLE"</span><h2>"从资料到关系，井然有序。"</h2><p>"浏览用户、搜索姓名与邮箱，或打开一份资料继续完善。"</p><a class="button dark" href="/users" data-topcoat-link="intent">"进入用户目录 →"</a></div>
      <div class="welcome-art" aria-hidden="true"><span>"A"</span><span>"B"</span><span>"C"</span><div>"CONNECTED"</div></div>
    </section>
    <section class="panel">
      <div class="section-heading"><div><p class="eyebrow">"RECENTLY ADDED"</p><h2>"最近加入"</h2></div>link(href: "/users", "查看全部 →")</div>
      user_table(users: latest)
    </section>
  })
}

#[page("/users", with(PageTitle("用户管理")))]
async fn directory(cx: &Cx) -> Result<impl View> {
  let query = query_params::<DirectoryQuery>(cx)?;
  let initial_query = query.q.clone().unwrap_or_default();
  let notice = match query.notice.as_deref() {
    Some("created") => Some("用户已创建，可以继续查看或编辑资料。"),
    Some("updated") => Some("用户资料已更新。"),
    Some("deleted") => Some("用户已删除。"),
    _ => None,
  };
  Ok(view! {
    <div class="heading-row">
      page_heading(eyebrow: "PEOPLE DIRECTORY", title: "用户管理", description: "每一位用户，一份清晰的资料。")
      <a class="button primary" href="/users/new" data-topcoat-link="intent">"＋ 新建用户"</a>
    </div>
    if let Some(message) = notice { <div class="notice success" role="status">(message)</div> }
    <div data-directory-workspace="" data-initial-query=(initial_query.clone())>
      <section class="panel interactive-directory" data-directory-app="" hidden=(true)></section>
      <div data-directory-fallback="">user_directory(initial_query: initial_query)</div>
    </div>
  })
}

#[shard]
async fn user_directory(cx: &Cx, initial_query: String) -> Result<impl View> {
  let query = signal(cx, || initial_query);
  let search = query.get();
  if search.chars().count() > 120 || search.chars().any(char::is_control) {
    return Err(bad_request("搜索内容不能超过 120 个字符，且不能包含控制字符。").into());
  }
  let users: Vec<User> = read_api(cx, "/users").await?;
  let total = users.len();
  let search = search.trim().to_lowercase();
  let matches: Vec<_> = users
    .into_iter()
    .filter(|user| {
      user.name.to_lowercase().contains(&search) || user.email.to_lowercase().contains(&search)
    })
    .collect();
  let count = matches.len();
  Ok(view! {
    <section class="panel" id="user-directory">
      <div class="directory-toolbar">
        <form method="get" action="/users" role="search" class="search-form">
          <label class="sr-only" for="search">"搜索用户"</label>
          <input id="search" name="q" type="search" placeholder="搜索姓名或邮箱…" maxlength="120" :value=$(query.get()) @input=$(|event: Event| query.set(event.target.value))>
          <button class="button secondary" type="submit">"搜索"</button>
        </form>
        <div class="directory-tools"><p class="muted" aria-live="polite">"显示 " <strong>(count)</strong> " / " (total) " 位用户"</p><button class="button secondary" type="button" data-export-users="" data-typescript-control="" hidden=(true)>"导出 CSV"</button></div>
      </div>
      if count == 0 && total > 0 {
        <div class="empty-state"><span class="empty-icon">"⌕"</span><h3>"没有找到匹配的用户"</h3><p>"换一个姓名或邮箱试试。"</p><a href="/users" data-topcoat-link="never">"清除搜索"</a></div>
      } else {
        user_table(users: matches)
      }
    </section>
  })
}

#[component]
async fn user_table(cx: &Cx, users: Vec<User>) -> Result<impl View> {
  Ok(view! {
    if users.is_empty() {
      <div class="empty-state"><span class="empty-icon">"＋"</span><h3>"你的用户目录，从这里开始"</h3><p>"添加第一位用户，让这个工作区热闹起来。"</p><a class="button primary" href="/users/new" data-topcoat-link="intent">"创建第一位用户"</a></div>
    } else {
      <div class="table-scroll"><table>
        <caption class="sr-only">"用户列表"</caption>
        <thead><tr><th scope="col">"用户"</th><th scope="col">"邮箱"</th><th scope="col">"编号"</th><th scope="col">"操作"</th></tr></thead>
        <tbody>
          for user in users {
            <tr id=(format!("user-{}", user.id))>
              <td><div class="person"><span class="avatar">(user.name.chars().next().unwrap_or('?'))</span><a href=(format!("/users/{}", user.id)) data-topcoat-link="intent">(&user.name)</a></div></td>
              <td class="muted">(&user.email)</td><td class="user-id">"#" (user.id)</td>
              <td><div class="row-actions"><a href=(format!("/users/{}", user.id)) data-topcoat-link="intent">"查看"</a><a href=(format!("/users/{}/edit", user.id)) data-topcoat-link="intent">"编辑"</a></div></td>
            </tr>
          }
        </tbody>
      </table></div>
    }
  })
}

#[page("/users/new", with(PageTitle("新建用户")))]
async fn new_user(cx: &Cx) -> Result<impl View> {
  Ok(view! { user_editor(id: None, input: UserInput::default(), error: None) })
}

#[page("/users/{user_id}/edit", with(PageTitle("编辑用户")))]
async fn edit_user(cx: &Cx) -> Result<impl View> {
  let id = *user_id(cx)?;
  let user: User = read_api(cx, &format!("/users/{id}")).await?;
  Ok(
    view! { user_editor(id: Some(id), input: UserInput { name: user.name, email: user.email }, error: None) },
  )
}

#[component]
async fn user_editor(
  cx: &Cx,
  id: Option<u64>,
  input: UserInput,
  error: Option<String>,
) -> Result<impl View> {
  let name = signal(cx, || input.name);
  let email = signal(cx, || input.email);
  let title = if id.is_some() {
    "编辑用户资料"
  } else {
    "认识一位新用户。"
  };
  let action = id.map_or_else(
    || "/users/create".to_owned(),
    |id| format!("/users/{id}/edit"),
  );
  Ok(view! {
    page_heading(eyebrow: "MAKE A CONNECTION", title: title, description: "填写基本信息，右侧名片会随输入实时更新。")
    <div class="editor-grid">
      <section class="panel editor-panel">
        <h2>"基本资料"</h2><p class="muted">"姓名和邮箱均为必填项。"</p>
        if let Some(message) = error { <div class="notice error" role="alert">(message)</div> }
        <form method="post" action=(action) class="editor-form" data-user-form="" data-user-id=(id.map(|id| id.to_string()))>
          <div class="form-feedback" data-form-feedback="" hidden=(true) tabindex="-1"></div>
          <label for="name">"姓名" <span>"*"</span></label>
          <input id="name" name="name" autocomplete="name" required=(true) placeholder="例如：林小满" :value=$(name.get()) @input=$(|event: Event| name.set(event.target.value))>
          <label for="email">"邮箱" <span>"*"</span></label>
          <input id="email" name="email" type="email" autocomplete="email" required=(true) placeholder="hello@example.com" :value=$(email.get()) @input=$(|event: Event| email.set(event.target.value))>
          <p class="field-hint">"用于识别这份用户资料。"</p>
          <div class="form-actions"><button class="button primary" type="submit">(if id.is_some() { "保存修改" } else { "创建用户" })</button><a class="button secondary" href="/users" data-topcoat-link="intent">"取消"</a></div>
        </form>
      </section>
      <aside class="preview-column">
        <p class="eyebrow">"LIVE PREVIEW"</p>
        <div class="profile-preview"><span class="preview-label">"ATELIER / PEOPLE"</span><div class="preview-avatar">"a."</div><h2 id="preview-name">$(name.get())</h2><p id="preview-email">$(email.get())</p><span class="preview-footnote">"每一份资料，都是新的开始。"</span></div>
        <p class="field-hint">"这只是预览，点击保存后才会更新用户资料。"</p>
      </aside>
    </div>
  })
}

#[page(POST "/users/create", with(PageTitle("新建用户")))]
async fn submit_create(cx: &Cx, Form(input): Form<UserInput>) -> Result<impl View> {
  let reply = call_api(cx, Method::POST, "/users", Some(&input)).await?;
  if reply.status.is_success() {
    return Err(see_other("/users?notice=created").into());
  }
  Ok(view! { (reply.status) user_editor(id: None, input: input, error: Some(reply.message())) })
}

#[page(POST "/users/{user_id}/edit", with(PageTitle("编辑用户")))]
async fn submit_update(cx: &Cx, Form(input): Form<UserInput>) -> Result<impl View> {
  let id = *user_id(cx)?;
  let reply = call_api(cx, Method::PUT, &format!("/users/{id}"), Some(&input)).await?;
  if reply.status.is_success() {
    return Err(see_other("/users?notice=updated").into());
  }
  Ok(view! { (reply.status) user_editor(id: Some(id), input: input, error: Some(reply.message())) })
}

#[page("/users/{user_id}", with(PageTitle("用户详情")))]
async fn user_detail(cx: &Cx) -> Result<impl View> {
  let id = *user_id(cx)?;
  let user: User = read_api(cx, &format!("/users/{id}")).await?;
  Ok(view! {
    <div data-user-profile=(id)>
    <div class="heading-row">page_heading(eyebrow: "PERSONAL PROFILE", title: "用户详情", description: "一份资料，记录一次连接。")<a class="button primary" href=(format!("/users/{id}/edit")) data-topcoat-link="intent">"编辑资料"</a></div>
    <section class="panel detail-panel"><div class="person"><span class="avatar large">(user.name.chars().next().unwrap_or('?'))</span><div><h2>(&user.name)</h2><p class="muted">"用户 #" (id)</p></div></div><dl><div><dt>"姓名"</dt><dd>(&user.name)</dd></div><div><dt>"邮箱"</dt><dd>(&user.email) <button class="button secondary copy-button" type="button" data-copy-email=(&user.email) data-typescript-control="" hidden=(true)>"复制邮箱"</button></dd></div><div><dt>"用户编号"</dt><dd>(id)</dd></div></dl><a href=(format!("/api/users/{id}")) target="_blank" rel="noopener">"查看 JSON 数据 ↗"</a></section>
    <section class="danger-zone"><div><h2>"删除用户"</h2><p>"删除后，这份用户资料将从当前工作区移除。"</p></div>delete_control(id: id)</section>
    </div>
  })
}

#[component]
async fn delete_control(cx: &Cx, id: u64) -> Result<impl View> {
  let armed = signal(cx, || false);
  Ok(view! {
    <form method="post" action=(format!("/users/{id}/delete")) data-delete-user=(id)>
      <div class="form-feedback" data-form-feedback="" hidden=(true) tabindex="-1"></div>
      <button class="button danger" type="button" :hidden=$(armed.get()) @click=$(|_event| armed.set(true))>"删除用户"</button>
      <div class="delete-confirm" :hidden=$(!armed.get())><span>"确定删除这位用户？"</span><button class="button danger" type="submit">"确认删除"</button><button class="button secondary" type="button" @click=$(|_event| armed.set(false))>"取消删除"</button></div>
      <noscript><button class="button danger" type="submit">"确认删除用户"</button></noscript>
    </form>
  })
}

#[page(POST "/users/{user_id}/delete", with(PageTitle("删除用户")))]
async fn submit_delete(cx: &Cx) -> Result<impl View> {
  let id = *user_id(cx)?;
  let reply = call_api(cx, Method::DELETE, &format!("/users/{id}"), None).await?;
  if reply.status.is_success() {
    return Err(see_other("/users?notice=deleted").into());
  }
  Ok(
    view! { (reply.status) <div class="notice error" role="alert">(reply.message())</div>link(href: "/users", "返回用户目录") },
  )
}

#[page("/guide", with(PageTitle("功能与接口")))]
async fn guide(cx: &Cx) -> Result<impl View> {
  Ok(view! {
    page_heading(eyebrow: "BUILT TOGETHER", title: "Topcoat × Axum × TypeScript × React", description: "服务端页面、浏览器交互与后端接口，共同完成一次用户操作。")
    <section class="panel" data-react-demo="" aria-label="React 第三方组件演示">
      <div class="react-demo"><h2>"React 第三方组件演示"</h2><p>"正在加载 React 与 react-colorful 颜色选择器…"</p><noscript><p>"请启用 JavaScript 体验 React 颜色选择与实时预览。"</p></noscript></div>
    </section>
    <div class="feature-grid">
      <article class="panel feature-card"><span class="eyebrow">"TOPCOAT / FRONTEND"</span><h2>"从 Rust 到浏览器"</h2><ul><li>"page 与 layout：服务端页面、嵌套布局"</li><li>"view! 与 component：复用表格、表单和名片"</li><li>"signal：实时预览、删除确认"</li><li>"shard：搜索结果局部更新"</li><li>"link：导航与页面预取"</li><li>"asset!：本地样式和浏览器运行时打包"</li></ul></article>
      <article class="panel feature-card"><span class="eyebrow">"TYPESCRIPT / INTERACTION"</span><h2>"看得见的交互工作台"</h2><ul><li>"卡片与列表切换，彩色头像和选中高亮"</li><li>"即时搜索、邮箱分类、排序与分页"</li><li>"快速编辑弹窗：实时校验、预览和完整度"</li><li>"跨页选择、批量删除、失败项保留重试"</li><li>"导出筛选结果、一键复制邮箱、搜索快捷键"</li><li>"异步 CRUD、加载骨架和状态提示"</li></ul><a href="/users" data-topcoat-link="intent">"打开交互工作台 →"</a></article>
      <article class="panel feature-card"><span class="eyebrow">"AXUM / BACKEND"</span><h2>"同一套 CRUD"</h2><p>"页面读取通过进程内 Tower 调用 Axum；TypeScript 通过 JSON API 异步保存与删除。普通表单也能调用相同的后端逻辑。"</p><p>"所有入口复用输入校验、状态码和共享存储。"</p><a href="/api/users" target="_blank" rel="noopener">"打开用户 API ↗"</a></article>
    </div>
    <section class="panel"><div class="section-heading"><div><p class="eyebrow">"ENDPOINT MAP"</p><h2>"页面操作与接口对应"</h2></div></div><div class="table-scroll"><table><thead><tr><th>"操作"</th><th>"Topcoat 页面 / 表单"</th><th>"Axum API"</th></tr></thead><tbody><tr><td>"新建"</td><td>"GET /users/new · POST /users/create"</td><td><code>"POST /api/users"</code></td></tr><tr><td>"列表 / 搜索"</td><td>"GET /users?q=… · shard 局部渲染"</td><td><code>"GET /api/users"</code></td></tr><tr><td>"详情"</td><td>"GET /users/{id}"</td><td><code>"GET /api/users/{id}"</code></td></tr><tr><td>"编辑"</td><td>"GET /users/{id}/edit · POST 同路径"</td><td><code>"PUT /api/users/{id}"</code></td></tr><tr><td>"删除"</td><td>"POST /users/{id}/delete"</td><td><code>"DELETE /api/users/{id}"</code></td></tr></tbody></table></div></section>
  })
}

#[component]
async fn react_workspace(cx: &Cx) -> Result<impl View> {
  Ok(view! {
    <div data-react-workspace="">
      <section class="panel react-route-panel"><h1>"React 多页面工作区"</h1><p>"正在加载 React Router…"</p><noscript><p>"请启用 JavaScript 浏览 React 页面。"</p><a href="/users">"打开服务端用户管理"</a></noscript></section>
    </div>
  })
}

#[page("/react", with(PageTitle("React 多页面")))]
async fn react_index(cx: &Cx) -> Result<impl View> {
  Ok(view! { react_workspace() })
}

#[page("/react/{*react_path}", with(PageTitle("React 多页面")))]
async fn react_routes(cx: &Cx) -> Result<impl View> {
  Ok(view! { react_workspace() })
}
