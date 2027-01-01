#[path = "view/client.rs"]
mod client;
#[path = "view/metadata.rs"]
mod metadata;

use std::time::Duration;

use clap::Parser;
use client::{
  Client, Host, Snapshot,
  protocol::{CellValue, Page, Row},
};
use gpui::{prelude::*, *};

#[derive(Parser)]
#[command(
  name = "olpc-view",
  about = "GPUI viewer for OpenRaft physical shards and local RocksDB replicas"
)]
struct Options {
  #[arg(
    long,
    required_unless_present = "metadata_node",
    help = "HTTP base URL; repeat for every node, including Kubernetes proxy URLs"
  )]
  node: Vec<String>,
  #[arg(
    long,
    help = "Metadata cluster HTTP base URL; repeat for leader failover"
  )]
  metadata_node: Vec<String>,
  #[arg(long, default_value = "", help = "Key prefix filter")]
  prefix: String,
  #[arg(long, default_value_t = 15)]
  timeout_secs: u64,
  #[arg(
    long,
    help = "Check configured data shards and metadata records, then exit"
  )]
  check: bool,
}

struct Viewer {
  client: Option<Client>,
  metadata_view: Entity<metadata::MetadataView>,
  showing_metadata: bool,
  runtime: tokio::runtime::Handle,
  snapshot: Option<Snapshot>,
  selected: Option<String>,
  host_index: usize,
  cf: String,
  prefix: String,
  cursors: Vec<Option<String>>,
  page: Option<Page>,
  detail: Option<String>,
  error: Option<String>,
  loading: bool,
  generation: u64,
  pending: Option<tokio::task::AbortHandle>,
  task: Option<Task<()>>,
}

impl Viewer {
  fn new(
    client: Option<Client>,
    metadata_client: Option<Client>,
    runtime: tokio::runtime::Handle,
    prefix: String,
    cx: &mut Context<Self>,
  ) -> Self {
    let showing_metadata = metadata_client.is_some();
    let metadata_view =
      cx.new(|cx| metadata::MetadataView::new(metadata_client, runtime.clone(), cx));
    let mut viewer = Self {
      client,
      metadata_view,
      showing_metadata,
      runtime,
      prefix,
      snapshot: None,
      selected: None,
      host_index: 0,
      cf: "sm_data".into(),
      cursors: vec![None],
      page: None,
      detail: None,
      error: None,
      loading: false,
      generation: 0,
      pending: None,
      task: None,
    };
    if viewer.client.is_some() {
      viewer.refresh(cx);
    }
    viewer
  }

  fn cancel(&mut self) {
    if let Some(pending) = self.pending.take() {
      pending.abort();
    }
    self.generation += 1;
  }

  fn refresh(&mut self, cx: &mut Context<Self>) {
    let Some(client) = self.client.clone() else {
      return;
    };
    self.cancel();
    self.loading = true;
    self.page = None;
    self.detail = None;
    self.error = None;
    let generation = self.generation;
    let pending = self.runtime.spawn(async move { client.discover().await });
    self.pending = Some(pending.abort_handle());
    self.task = Some(cx.spawn(async move |viewer, cx| {
      let result = pending.await;
      let _ = viewer.update(cx, |viewer, cx| {
        if viewer.generation != generation {
          return;
        }
        viewer.loading = false;
        match result {
          Ok(Ok(snapshot)) => {
            if viewer
              .selected
              .as_ref()
              .is_none_or(|id| !snapshot.topology.groups.contains_key(id))
            {
              viewer.selected = snapshot.topology.groups.keys().next().cloned();
            }
            viewer.snapshot = Some(snapshot);
            viewer.host_index = 0;
            viewer.cursors = vec![None];
            viewer.load_page(cx);
          }
          Ok(Err(error)) => viewer.error = Some(format!("{error:#}")),
          Err(error) => viewer.error = Some(error.to_string()),
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn hosts(&self) -> Vec<Host> {
    match (&self.snapshot, &self.selected) {
      (Some(snapshot), Some(group_id)) => snapshot.hosts_for(group_id),
      _ => Vec::new(),
    }
  }

  fn load_page(&mut self, cx: &mut Context<Self>) {
    let Some(client) = self.client.clone() else {
      return;
    };
    self.cancel();
    self.page = None;
    self.detail = None;
    self.error = None;
    self.loading = false;
    let host = self.hosts().get(self.host_index).cloned();
    let Some(host) = host else {
      self.error = Some(
        "此分片没有可访问的副本。请通过 --node 提供持有该分片的节点 HTTP 地址，再刷新拓扑。".into(),
      );
      cx.notify();
      return;
    };
    let Some(group_id) = self.selected.clone() else {
      return;
    };
    self.loading = true;
    let cf = self.cf.clone();
    let prefix = self.prefix.clone();
    let cursor = self.cursors.last().cloned().flatten();
    let generation = self.generation;
    let pending = self.runtime.spawn(async move {
      client
        .page(&host, &group_id, &cf, &prefix, cursor.as_deref())
        .await
    });
    self.pending = Some(pending.abort_handle());
    self.task = Some(cx.spawn(async move |viewer, cx| {
      let result = pending.await;
      let _ = viewer.update(cx, |viewer, cx| {
        if viewer.generation != generation {
          return;
        }
        viewer.loading = false;
        match result {
          Ok(Ok(page)) => viewer.page = Some(page),
          Ok(Err(error)) => viewer.error = Some(format!("{error:#}")),
          Err(error) => viewer.error = Some(error.to_string()),
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn select(&mut self, group_id: String, cx: &mut Context<Self>) {
    self.showing_metadata = false;
    self.selected = Some(group_id);
    self.host_index = 0;
    self.cursors = vec![None];
    self.load_page(cx);
  }
}

impl Drop for Viewer {
  fn drop(&mut self) {
    self.cancel();
  }
}

fn button(label: impl Into<SharedString>, active: bool) -> Stateful<Div> {
  let label = label.into();
  div()
    .id(label.clone())
    .px_3()
    .py_2()
    .rounded_md()
    .cursor_pointer()
    .bg(rgb(if active { 0x244e75 } else { 0x203044 }))
    .hover(|style| style.bg(rgb(0x315170)))
    .child(label)
}

fn display_value(value: &CellValue) -> String {
  use sonic_rs::JsonValueTrait;

  match value {
    CellValue::Json(value) => value
      .as_str()
      .map(format_json_text)
      .unwrap_or_else(|| sonic_rs::to_string_pretty(value).unwrap_or_default()),
    CellValue::Text(value) => format_json_text(value),
    CellValue::Binary => "[二进制数据]".into(),
    CellValue::Truncated => "[值超过 4096 字节，仅显示长度]".into(),
    CellValue::InvalidJson => "[无效 JSON]".into(),
  }
}

fn format_json_text(text: &str) -> String {
  if let Some(value) = decode_json_text(text) {
    return sonic_rs::to_string_pretty(&value)
      .unwrap_or_else(|error| format!("JSON 格式化失败：{error}"));
  }
  text.to_owned()
}

fn decode_json_text(text: &str) -> Option<sonic_rs::Value> {
  text
    .trim_start()
    .starts_with(['{', '['])
    .then(|| sonic_rs::from_str(text).ok())
    .flatten()
}

fn row_detail(row: &Row) -> String {
  use sonic_rs::JsonValueTrait;

  let value = match &row.value {
    CellValue::Json(value) => value
      .as_str()
      .and_then(decode_json_text)
      .unwrap_or_else(|| value.clone()),
    CellValue::Text(text) => decode_json_text(text).unwrap_or_else(|| sonic_rs::json!(text)),
    value => sonic_rs::json!(display_value(value)),
  };
  sonic_rs::to_string_pretty(&sonic_rs::json!({
    "key": row.key,
    "value": value,
    "key_bytes": row.key_bytes,
    "value_bytes": row.value_bytes,
    "migration_history": row.migrations,
  }))
  .unwrap_or_else(|error| format!("记录格式化失败：{error}"))
}

fn json_text(text: &str) -> Div {
  div()
    .flex()
    .flex_col()
    .flex_shrink_0()
    .font_family("Menlo")
    .text_sm()
    .children(text.lines().map(|line| {
      let indentation = line.len() - line.trim_start_matches(' ').len();
      div()
        .h(px(20.))
        .flex_shrink_0()
        .pl(px(indentation as f32 * 8.))
        .whitespace_nowrap()
        .child(line.trim_start_matches(' ').to_owned())
    }))
}

fn compact(text: &str, limit: usize) -> String {
  let mut preview = String::new();
  for character in text.chars().take(limit) {
    if character.is_control() {
      preview.extend(character.escape_debug());
    } else {
      preview.push(character);
    }
  }
  if text.chars().count() > limit {
    preview.push('…');
  }
  preview
}

fn key_label(key: &str) -> String {
  let characters: Vec<_> = key.chars().collect();
  if characters.len() <= 40 {
    return compact(key, 40);
  }
  let head: String = characters[.. 18].iter().collect();
  let tail: String = characters[characters.len() - 18 ..].iter().collect();
  format!("{}…{}", compact(&head, 18), compact(&tail, 18))
}

impl Render for Viewer {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let mut sidebar = div()
      .id("shards")
      .flex_1()
      .min_h_0()
      .overflow_y_scroll()
      .p_3()
      .bg(rgb(0x111f30))
      .child(div().text_lg().mb_3().child("业务集合 / 物理分片"));
    if let Some(snapshot) = &self.snapshot {
      sidebar = sidebar.child(div().mb_3().text_sm().child(format!(
        "拓扑 v{} · {} 个物理分片",
        snapshot.topology.version,
        snapshot.topology.groups.len()
      )));
      for (group_id, shard) in &snapshot.topology.groups {
        let selected = !self.showing_metadata && self.selected.as_ref() == Some(group_id);
        let id = group_id.clone();
        let available = snapshot.hosts_for(group_id).len();
        sidebar = sidebar.child(
          div()
            .id(SharedString::from(format!("shard:{group_id}")))
            .p_3()
            .mb_2()
            .rounded_md()
            .cursor_pointer()
            .bg(rgb(if selected { 0x244e75 } else { 0x182a3c }))
            .on_click(cx.listener(move |viewer, _, _, cx| viewer.select(id.clone(), cx)))
            .child(
              div()
                .text_sm()
                .text_color(rgb(0x73c9c3))
                .child(shard.collection.clone()),
            )
            .child(group_id.clone())
            .child(div().text_xs().child(format!(
                "[{}, {})",
                shard
                  .start
                  .as_deref()
                  .map(|text| compact(text, 18))
                  .unwrap_or("−∞".into()),
                shard
                  .end
                  .as_deref()
                  .map(|text| compact(text, 18))
                  .unwrap_or("+∞".into())
              )))
            .child(div().text_xs().child(format!(
              "已连接 {available} / {} 个副本",
              shard.replicas.len()
            ))),
        );
      }
      for warning in &snapshot.warnings {
        sidebar = sidebar.child(
          div()
            .text_xs()
            .mb_2()
            .text_color(rgb(0xf0bb70))
            .child(warning.clone()),
        );
      }
    }
    if self.snapshot.is_none() {
      if let Some(error) = &self.error {
        sidebar = sidebar.child(
          div()
            .text_xs()
            .text_color(rgb(0xf0bb70))
            .child(error.clone()),
        );
      } else if self.client.is_none() {
        sidebar = sidebar.child(div().text_sm().child("未配置业务节点"));
      } else if self.loading {
        sidebar = sidebar.child(div().text_sm().child("正在读取业务分片…"));
      }
    }
    let sidebar = div()
      .flex()
      .flex_col()
      .w(px(320.))
      .flex_shrink_0()
      .h_full()
      .bg(rgb(0x111f30))
      .child(
        div()
          .flex()
          .flex_col()
          .flex_shrink_0()
          .p_3()
          .gap_3()
          .child(div().text_lg().child("中心集群"))
          .child(
            button("中心元数据 · meta 表", self.showing_metadata)
              .w_full()
              .on_click(cx.listener(|viewer, _, _, cx| {
                viewer.showing_metadata = true;
                cx.notify();
              })),
          ),
      )
      .child(sidebar);
    if self.showing_metadata {
      return div()
        .size_full()
        .flex()
        .bg(rgb(0x152335))
        .text_color(rgb(0xe5edf5))
        .text_sm()
        .child(sidebar)
        .child(self.metadata_view.clone());
    }
    let mut toolbar = div()
      .flex()
      .gap_2()
      .items_center()
      .child(button("刷新拓扑", false).on_click(cx.listener(|viewer, _, _, cx| viewer.refresh(cx))))
      .child(
        button("刷新数据", false).on_click(cx.listener(|viewer, _, _, cx| viewer.load_page(cx))),
      );
    for cf in ["sm_data", "default", "sm_meta", "meta", "logs"] {
      toolbar = toolbar.child(button(cf, self.cf == cf).on_click(cx.listener(
        move |viewer, _, _, cx| {
          viewer.cf = cf.into();
          viewer.cursors = vec![None];
          viewer.load_page(cx);
        },
      )));
    }
    let mut replicas = div().flex().flex_wrap().gap_2();
    for (index, host) in self.hosts().iter().enumerate() {
      replicas = replicas.child(
        button(
          format!("副本 {} · {}", index + 1, compact(&host.node_id, 16)),
          index == self.host_index,
        )
        .on_click(cx.listener(move |viewer, _, _, cx| {
          viewer.host_index = index;
          viewer.cursors = vec![None];
          viewer.load_page(cx);
        })),
      );
    }
    let mut content = div()
      .flex()
      .flex_col()
      .flex_1()
      .min_w_0()
      .gap_3()
      .p_4()
      .child(
        div().text_xl().child(
          self
            .selected
            .clone()
            .unwrap_or("OpenRaft 数据浏览器".into()),
        ),
      )
      .child(
        div()
          .text_sm()
          .text_color(rgb(0x99adbf))
          .child("本机 RocksDB 快照预览 · 每页最多 100 条 · 副本读取可能滞后，请刷新查看"),
      )
      .child(toolbar)
      .child(replicas)
      .child(div().text_xs().child(format!(
        "键前缀：{}",
        if self.prefix.is_empty() {
          "(全部)".into()
        } else {
          compact(&self.prefix, 120)
        }
      )));
    if let Some(host) = self.hosts().get(self.host_index) {
      content = content.child(div().text_xs().child(host.url.clone()));
    }
    if self.loading {
      content = content.child(div().child("正在读取…"));
    }
    if let Some(error) = &self.error {
      content = content.child(div().text_color(rgb(0xffa49a)).child(error.clone()));
    }
    let row_count = self.page.as_ref().map_or(0, |page| page.rows.len());
    if let Some(page) = &self.page {
      let detail = sonic_rs::to_string_pretty(&page.migration_segments).unwrap_or_default();
      content = content.child(
        button(
          format!(
            "迁移段 {} · 查看状态、批次与校验摘要",
            page.migration_segments.len()
          ),
          false,
        )
        .on_click(cx.listener(move |viewer, _, _, cx| {
          viewer.detail = Some(detail.clone());
          cx.notify();
        })),
      );
    }
    content = content.child(
      div()
        .flex()
        .gap_3()
        .text_sm()
        .text_color(rgb(0x99adbf))
        .child(div().w(px(280.)).flex_shrink_0().child("键"))
        .child(div().flex_1().min_w_0().child("值（点击查看 / 复制预览）"))
        .child(div().w(px(170.)).flex_shrink_0().child("迁移状态（历史）"))
        .child(div().w(px(115.)).flex_shrink_0().child("键 / 值 字节数")),
    );
    content = content.child(
      uniform_list(
        "rows",
        row_count,
        cx.processor(|viewer, range: std::ops::Range<usize>, _, cx| {
          range
            .map(|index| {
              let row = &viewer.page.as_ref().unwrap().rows[index];
              let value = display_value(&row.value);
              let migration = row
                .migrations
                .last()
                .map(|mark| format!("{:?} / {:?}", mark.role, mark.state))
                .unwrap_or_else(|| "—".into());
              let detail = row_detail(row);
              div()
                .id(index)
                .h(px(36.))
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .border_b_1()
                .border_color(rgb(0x26394d))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(0x203044)))
                .on_click(cx.listener(move |viewer, _, _, cx| {
                  viewer.detail = Some(detail.clone());
                  cx.notify();
                }))
                .child(
                  div()
                    .w(px(280.))
                    .flex_shrink_0()
                    .truncate()
                    .child(key_label(&row.key)),
                )
                .child(
                  div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(compact(&value.replace('\n', " "), 100)),
                )
                .child(
                  div()
                    .w(px(170.))
                    .flex_shrink_0()
                    .truncate()
                    .child(migration),
                )
                .child(
                  div()
                    .w(px(115.))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(format!("{} / {}", row.key_bytes, row.value_bytes)),
                )
            })
            .collect()
        }),
      )
      .flex_1()
      .min_h_0(),
    );
    let has_next = self.page.as_ref().is_some_and(|page| page.next.is_some());
    let has_previous = self.cursors.len() > 1;
    content = content.child(
      div()
        .flex()
        .gap_3()
        .items_center()
        .child(
          button("上一页", false)
            .opacity(if has_previous { 1.0 } else { 0.4 })
            .on_click(cx.listener(|viewer, _, _, cx| {
              if !viewer.loading && viewer.cursors.len() > 1 {
                viewer.cursors.pop();
                viewer.load_page(cx);
              }
            })),
        )
        .child(div().child(format!("第 {} 页 · {row_count} 条", self.cursors.len())))
        .child(
          button("下一页", false)
            .opacity(if has_next { 1.0 } else { 0.4 })
            .on_click(cx.listener(|viewer, _, _, cx| {
              if !viewer.loading
                && let Some(next) = viewer.page.as_ref().and_then(|page| page.next.clone())
              {
                viewer.cursors.push(Some(next));
                viewer.load_page(cx);
              }
            })),
        ),
    );
    if let Some(detail) = &self.detail {
      content = content.child(
        div()
          .flex()
          .flex_col()
          .h(px(300.))
          .flex_shrink_0()
          .gap_2()
          .child(
            button("复制预览", false).on_click(cx.listener(|viewer, _, _, cx| {
              if let Some(detail) = &viewer.detail {
                cx.write_to_clipboard(ClipboardItem::new_string(detail.clone()));
              }
            })),
          )
          .child(
            div()
              .id("detail")
              .overflow_scroll()
              .flex_1()
              .min_h_0()
              .p_3()
              .rounded_md()
              .bg(rgb(0x111f30))
              .child(json_text(detail)),
          ),
      );
    }
    div()
      .size_full()
      .flex()
      .bg(rgb(0x152335))
      .text_color(rgb(0xe5edf5))
      .text_sm()
      .child(sidebar)
      .child(content)
  }
}

#[cfg(target_os = "macos")]
fn application() -> anyhow::Result<Application> {
  Ok(Application::with_platform(std::rc::Rc::new(
    gpui_platform_macos::MacPlatform::new(false),
  )))
}

#[cfg(not(target_os = "macos"))]
fn application() -> anyhow::Result<Application> {
  anyhow::bail!("图形界面目前仅支持 macOS；其他平台可使用 --check 检查分片和元数据")
}

fn main() -> anyhow::Result<()> {
  let options = Options::parse();
  anyhow::ensure!(options.timeout_secs > 0, "--timeout-secs 必须大于 0");
  let runtime = tokio::runtime::Runtime::new()?;
  let timeout = Duration::from_secs(options.timeout_secs);
  let client = if options.node.is_empty() {
    None
  } else {
    Some(Client::new(options.node, timeout)?)
  };
  let metadata_client = if options.metadata_node.is_empty() {
    None
  } else {
    Some(Client::new(options.metadata_node, timeout)?)
  };
  if options.check {
    return runtime.block_on(async {
      if let Some(client) = &client {
        let snapshot = client.discover().await?;
        let mut missing = Vec::new();
        for (group_id, shard) in &snapshot.topology.groups {
          let hosts = snapshot.hosts_for(group_id);
          if let Some(host) = hosts.first() {
            let page = client
              .page(host, group_id, "sm_data", &options.prefix, None)
              .await?;
            println!(
              "{} / {} [{:?}, {:?}): {} rows, replicas {}/{}, next={}",
              shard.collection,
              group_id,
              shard.start,
              shard.end,
              page.rows.len(),
              hosts.len(),
              shard.replicas.len(),
              page.next.is_some()
            );
          } else {
            missing.push(group_id.clone());
          }
        }
        anyhow::ensure!(
          missing.is_empty(),
          "分片缺少可访问副本：{}",
          missing.join(", ")
        );
      }
      if let Some(client) = &metadata_client {
        let catalog = client.metadata().await?;
        println!(
          "metadata: {} clusters; source={}",
          catalog.records.len(),
          catalog.source
        );
        for record in &catalog.records {
          println!(
            "metadata / {}: record version={}, topology version={}, tables={}, physical groups={}",
            record.cluster_id,
            record.version,
            record.topology.version,
            record.tables().len(),
            record.topology.groups.len()
          );
          for table in record.tables() {
            println!(
              "  {}: initial replicas={}, physical shards={}",
              table.name,
              table.initial_replicas,
              table.shards.len()
            );
          }
        }
      }
      Ok(())
    });
  }
  let handle = runtime.handle().clone();
  application()?
    .with_quit_mode(QuitMode::LastWindowClosed)
    .run(move |cx: &mut App| {
      let bounds = Bounds::centered(None, size(px(1360.), px(900.)), cx);
      let opening = cx.open_window(
        WindowOptions {
          window_bounds: Some(WindowBounds::Windowed(bounds)),
          window_min_size: Some(size(px(1100.), px(700.))),
          ..Default::default()
        },
        move |window, cx| {
          window.set_window_title("OpenRaft · 分片数据浏览器");
          cx.new(|cx| Viewer::new(client, metadata_client, handle, options.prefix, cx))
        },
      );
      cx.spawn(async move |cx| match opening.await {
        Ok(_) => {
          cx.update(|cx| cx.activate(true));
        }
        Err(error) => {
          eprintln!("打开窗口失败：{error:#}");
          cx.update(|cx| cx.quit());
        }
      })
      .detach();
    });
  Ok(())
}

#[cfg(test)]
mod tests {
  use clap::Parser as _;
  use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, json};

  use super::{CellValue, Options, Row, display_value, row_detail};

  #[test]
  fn migration_json_is_decoded_and_indented_in_text_and_json_strings() -> anyhow::Result<()> {
    let history = r#"[{"migration_id":"mig-1","role":"source","state":"deleted","verification":{"rows":18446744073709551615,"sha256":"摘要"}}]"#;
    for cell in [
      CellValue::Text(history.into()),
      CellValue::Json(json!(history)),
    ] {
      let formatted = display_value(&cell);
      assert!(formatted.starts_with("[\n  {\n"));
      assert!(formatted.contains("\n    \"migration_id\": \"mig-1\""));
      assert!(formatted.contains("\n    \"verification\": {\n"));
      let decoded: Value = sonic_rs::from_str(&formatted)?;
      assert_eq!(decoded[0]["verification"]["rows"].as_u64(), Some(u64::MAX));
      assert_eq!(decoded[0]["verification"]["sha256"].as_str(), Some("摘要"));
    }
    Ok(())
  }

  #[test]
  fn row_detail_is_valid_json_with_structured_migration_history() -> anyhow::Result<()> {
    let row: Row = sonic_rs::from_str(
      r#"{
      "key":"demo:users:001","key_bytes":14,"value_bytes":20,
      "value":{"kind":"text","data":"{\"name\":\"用户一\",\"enabled\":true}"},
      "migrations":[{"migration_id":"mig-1","role":"target","state":"completed"}]
    }"#,
    )?;
    let detail = row_detail(&row);
    assert!(detail.contains("\n  \"migration_history\": [\n"));
    let decoded: Value = sonic_rs::from_str(&detail)?;
    assert_eq!(decoded["key"].as_str(), Some("demo:users:001"));
    assert_eq!(decoded["value"]["name"].as_str(), Some("用户一"));
    assert_eq!(decoded["value"]["enabled"].as_bool(), Some(true));
    assert_eq!(
      decoded["migration_history"][0]["role"].as_str(),
      Some("target")
    );
    assert_eq!(
      decoded["migration_history"][0]["state"].as_str(),
      Some("completed")
    );
    Ok(())
  }

  #[test]
  fn row_detail_preserves_plain_strings_and_invalid_json() -> anyhow::Result<()> {
    for text in ["123", "true", "null", "{broken}", "plain text"] {
      for value in [CellValue::Text(text.into()), CellValue::Json(json!(text))] {
        assert_eq!(display_value(&value), text);
        let row = Row {
          key: "key".into(),
          value,
          key_bytes: 3,
          value_bytes: text.len(),
          migrations: Vec::new(),
        };
        let decoded: Value = sonic_rs::from_str(&row_detail(&row))?;
        assert_eq!(decoded["value"].as_str(), Some(text));
        assert_eq!(
          decoded["migration_history"]
            .as_array()
            .map(|array| array.len()),
          Some(0)
        );
      }
    }
    Ok(())
  }

  #[test]
  fn options_support_data_metadata_and_combined_connections() {
    assert!(Options::try_parse_from(["olpc-view"]).is_err());
    let metadata = Options::try_parse_from([
      "olpc-view",
      "--metadata-node",
      "http://localhost:3501",
      "--check",
    ])
    .unwrap();
    assert!(metadata.node.is_empty());
    assert_eq!(metadata.metadata_node.len(), 1);
    assert!(metadata.check);
    let data = Options::try_parse_from(["olpc-view", "--node", "http://localhost:3001"]).unwrap();
    assert!(data.metadata_node.is_empty());
    let combined = Options::try_parse_from([
      "olpc-view",
      "--node",
      "http://localhost:3001",
      "--metadata-node",
      "http://localhost:3501",
    ])
    .unwrap();
    assert_eq!(combined.node.len(), 1);
    assert_eq!(combined.metadata_node.len(), 1);
  }
}
