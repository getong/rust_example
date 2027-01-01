use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, ensure};
use gpui::{prelude::*, *};
use serde::{Deserialize, Serialize};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value};

use crate::{
  button,
  client::{Client, Shard},
  compact,
};

#[derive(Debug, Deserialize, Serialize)]
pub struct MetadataTopology {
  pub version: u64,
  pub groups: BTreeMap<String, Shard>,
  #[serde(flatten)]
  pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct MetadataRecord {
  pub cluster_id: String,
  pub version: u64,
  pub layout: Value,
  pub topology: MetadataTopology,
  pub settings: Value,
  #[serde(default)]
  pub config: BTreeMap<String, Value>,
  #[serde(flatten)]
  pub extra: BTreeMap<String, Value>,
}

pub struct TableInfo<'record> {
  pub name: &'record str,
  pub initial_replicas: usize,
  pub shards: Vec<(&'record str, &'record Shard)>,
}

impl MetadataRecord {
  fn validate(&self) -> anyhow::Result<()> {
    ensure!(
      !self.cluster_id.is_empty() && self.version > 0,
      "无效的元数据记录标识或版本"
    );
    let groups = self
      .layout
      .get("groups")
      .and_then(Value::as_object)
      .context("元数据缺少集合布局")?;
    ensure!(self.settings.is_object(), "元数据缺少调度参数");
    for (collection, replicas) in groups {
      ensure!(replicas.is_object(), "集合 {collection} 的副本布局无效");
      ensure!(
        self
          .topology
          .groups
          .values()
          .any(|shard| shard.collection == collection),
        "集合 {collection} 缺少物理分片"
      );
    }
    ensure!(
      self
        .topology
        .groups
        .values()
        .all(|shard| groups.contains_key(&shard.collection)),
      "物理分片所属集合不在布局中"
    );
    Ok(())
  }

  pub fn tables(&self) -> Vec<TableInfo<'_>> {
    let mut tables: Vec<_> = self
      .layout
      .get("groups")
      .and_then(Value::as_object)
      .into_iter()
      .flat_map(|groups| groups.iter())
      .map(|(name, replicas)| TableInfo {
        name,
        initial_replicas: replicas.as_object().map_or(0, |replicas| replicas.len()),
        shards: self
          .topology
          .groups
          .iter()
          .filter(|(_, shard)| shard.collection == name)
          .map(|(group_id, shard)| (group_id.as_str(), shard))
          .collect(),
      })
      .collect();
    tables.sort_unstable_by_key(|table| table.name);
    tables
  }

  fn migration_count(&self, field: &str) -> usize {
    self
      .topology
      .extra
      .get(field)
      .and_then(Value::as_array)
      .map_or(0, |values| values.len())
  }

  fn json(&self) -> String {
    sonic_rs::to_string_pretty(self).unwrap_or_else(|error| format!("序列化元数据失败：{error}"))
  }
}

pub struct Catalog {
  pub source: String,
  pub records: Vec<MetadataRecord>,
}

impl Catalog {
  pub fn new(source: String, mut records: Vec<MetadataRecord>) -> anyhow::Result<Self> {
    let mut clusters = BTreeSet::new();
    for record in &records {
      record
        .validate()
        .with_context(|| format!("集群 {} 的元数据无效", record.cluster_id))?;
      ensure!(
        clusters.insert(record.cluster_id.clone()),
        "元数据目录包含重复集群 {}",
        record.cluster_id
      );
    }
    records.sort_by(|left, right| left.cluster_id.cmp(&right.cluster_id));
    Ok(Self { source, records })
  }
}

pub struct MetadataView {
  client: Option<Client>,
  runtime: tokio::runtime::Handle,
  catalog: Option<Catalog>,
  selected: Option<String>,
  raw: bool,
  loading: bool,
  error: Option<String>,
  generation: u64,
  pending: Option<tokio::task::AbortHandle>,
  task: Option<Task<()>>,
}

impl MetadataView {
  pub fn new(
    client: Option<Client>,
    runtime: tokio::runtime::Handle,
    cx: &mut Context<Self>,
  ) -> Self {
    let mut view = Self {
      client,
      runtime,
      catalog: None,
      selected: None,
      raw: false,
      loading: false,
      error: None,
      generation: 0,
      pending: None,
      task: None,
    };
    view.refresh(cx);
    view
  }

  fn refresh(&mut self, cx: &mut Context<Self>) {
    if let Some(pending) = self.pending.take() {
      pending.abort();
    }
    self.generation += 1;
    self.catalog = None;
    self.error = None;
    self.loading = false;
    let Some(client) = self.client.clone() else {
      self.error = Some(
        "尚未配置中心节点。请添加 --metadata-node http://127.0.0.1:3501；Kubernetes \
         启动脚本会自动连接三个中心节点。"
          .into(),
      );
      cx.notify();
      return;
    };
    self.loading = true;
    let generation = self.generation;
    let pending = self.runtime.spawn(async move { client.metadata().await });
    self.pending = Some(pending.abort_handle());
    self.task = Some(cx.spawn(async move |view, cx| {
      let result = pending.await;
      let _ = view.update(cx, |view, cx| {
        if view.generation != generation {
          return;
        }
        view.loading = false;
        match result {
          Ok(Ok(catalog)) => {
            if view.selected.as_ref().is_none_or(|id| {
              !catalog
                .records
                .iter()
                .any(|record| &record.cluster_id == id)
            }) {
              view.selected = catalog
                .records
                .first()
                .map(|record| record.cluster_id.clone());
            }
            view.catalog = Some(catalog);
          }
          Ok(Err(error)) => view.error = Some(format!("{error:#}")),
          Err(error) => view.error = Some(error.to_string()),
        }
        cx.notify();
      });
    }));
    cx.notify();
  }

  fn selected_record(&self) -> Option<&MetadataRecord> {
    self
      .catalog
      .as_ref()?
      .records
      .iter()
      .find(|record| self.selected.as_ref() == Some(&record.cluster_id))
  }
}

impl Drop for MetadataView {
  fn drop(&mut self) {
    if let Some(pending) = self.pending.take() {
      pending.abort();
    }
  }
}

fn json_section(label: &str, value: &Value) -> Div {
  div()
    .flex()
    .flex_col()
    .gap_2()
    .p_3()
    .rounded_md()
    .bg(rgb(0x111f30))
    .child(div().text_color(rgb(0x73c9c3)).child(label.to_owned()))
    .child(super::json_text(
      &sonic_rs::to_string_pretty(value)
        .unwrap_or_else(|error| format!("JSON 格式化失败：{error}")),
    ))
}

impl Render for MetadataView {
  fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let mut toolbar = div()
      .flex()
      .flex_wrap()
      .items_center()
      .gap_2()
      .child(button("刷新元数据", false).on_click(cx.listener(|view, _, _, cx| view.refresh(cx))))
      .child(
        button("表信息", !self.raw).on_click(cx.listener(|view, _, _, cx| {
          view.raw = false;
          cx.notify();
        })),
      )
      .child(
        button("完整记录", self.raw).on_click(cx.listener(|view, _, _, cx| {
          view.raw = true;
          cx.notify();
        })),
      )
      .child(
        button("复制完整记录", false).on_click(cx.listener(|view, _, _, cx| {
          if let Some(record) = view.selected_record() {
            cx.write_to_clipboard(ClipboardItem::new_string(record.json()));
          }
        })),
      );
    let mut body = div()
      .id("metadata-content")
      .flex()
      .flex_col()
      .gap_3()
      .flex_1()
      .min_h_0()
      .overflow_scroll();
    if self.loading {
      body = body.child("正在读取中心元数据…");
    }
    if let Some(error) = &self.error {
      body = body.child(div().text_color(rgb(0xffa49a)).child(error.clone()));
    }
    if let Some(catalog) = &self.catalog {
      body = body.child(div().text_xs().child(format!(
        "数据来源：{} /metadata · {} 个集群",
        catalog.source,
        catalog.records.len()
      )));
      for record in &catalog.records {
        let cluster_id = record.cluster_id.clone();
        toolbar = toolbar.child(
          button(
            format!("集群 {}", record.cluster_id),
            self.selected.as_ref() == Some(&record.cluster_id),
          )
          .on_click(cx.listener(move |view, _, _, cx| {
            view.selected = Some(cluster_id.clone());
            cx.notify();
          })),
        );
      }
      if catalog.records.is_empty() {
        body = body.child("中心 meta 表为空，尚无注册的业务集群。");
      }
    }
    if let Some(record) = self.selected_record() {
      let tables = record.tables();
      body = body
        .child(div().text_lg().child(format!(
          "{} · 记录 v{} · 拓扑 v{}",
          record.cluster_id, record.version, record.topology.version
        )))
        .child(div().text_sm().child(format!(
          "{} 个集合 · {} 个物理分片 · {} 项迁移 · {} 项待清理",
          tables.len(),
          record.topology.groups.len(),
          record.migration_count("migrations"),
          record.migration_count("pending_cleanup")
        )));
      if self.raw {
        body = body.child(
          div()
            .p_3()
            .bg(rgb(0x111f30))
            .rounded_md()
            .child(super::json_text(&record.json())),
        );
      } else {
        for table in tables {
          let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(0x111f30))
            .child(
              div()
                .text_lg()
                .text_color(rgb(0x73c9c3))
                .child(table.name.to_owned()),
            )
            .child(div().text_sm().child(format!(
              "注册布局 {} 个副本 · 当前 {} 个物理分片",
              table.initial_replicas,
              table.shards.len()
            )));
          for (group_id, shard) in table.shards {
            card = card
              .child(div().text_sm().child(format!(
                  "{}   [{}, {})   当前 {} 个副本",
                  group_id,
                  shard
                    .start
                    .as_deref()
                    .map(|text| compact(text, 48))
                    .unwrap_or("−∞".into()),
                  shard
                    .end
                    .as_deref()
                    .map(|text| compact(text, 48))
                    .unwrap_or("+∞".into()),
                  shard.replicas.len()
                )))
              .child(
                div().text_xs().text_color(rgb(0x99adbf)).child(
                  shard
                    .replicas
                    .keys()
                    .map(|node| compact(node, 24))
                    .collect::<Vec<_>>()
                    .join(" · "),
                ),
              );
          }
          body = body.child(card);
        }
        body = body
          .child(json_section("调度参数 · settings", &record.settings))
          .child(json_section(
            "自定义表配置 · config",
            &sonic_rs::to_value(&record.config).unwrap_or_default(),
          ));
        for field in ["migrations", "pending_cleanup"] {
          if record.migration_count(field) > 0 {
            body = body.child(json_section(field, &record.topology.extra[field]));
          }
        }
      }
    }
    div()
      .flex()
      .flex_col()
      .flex_1()
      .min_w_0()
      .h_full()
      .p_4()
      .gap_3()
      .child(div().text_xl().child("中心集群 / meta 表"))
      .child(
        div()
          .text_sm()
          .text_color(rgb(0x99adbf))
          .child("通过中心 Leader 查询已提交的元数据 · 包含业务表布局、分片、副本及配置"),
      )
      .child(toolbar)
      .child(body)
  }
}

#[cfg(test)]
mod tests {
  use std::{
    io::{Read as _, Write as _},
    net::TcpListener,
    time::{Duration, Instant},
  };

  use anyhow::{Context as _, ensure};
  use sonic_rs::Value;

  use super::Catalog;
  use crate::client::Client;

  fn record(cluster_id: &str) -> Value {
    let replicas =
      sonic_rs::json!({"a": {"addr": "node-a"}, "b": {"addr": "node-b"}, "c": {"addr": "node-c"}});
    sonic_rs::json!({
      "cluster_id": cluster_id, "version": 11,
      "layout": {"groups": {"tasks": replicas, "users": replicas}},
      "topology": {
        "version": 24, "next_group_seq": 3,
        "groups": {
          "tasks": {"collection": "tasks", "start": null, "end": null, "replicas": replicas},
          "users": {"collection": "users", "start": null, "end": "m", "replicas": replicas},
          "users-s1": {"collection": "users", "start": "m", "end": null, "replicas": replicas}
        },
        "placement_nodes": [["a", {"addr": "node-a"}]],
        "migrations": [], "pending_cleanup": [], "last_migration_unix_ms": 42
      },
      "settings": {"split_keys": 100000, "auto_balance": false},
      "config": {"schemas": {"users": {"primary_key": "id"}}, "owner": cluster_id, "payload": "x".repeat(8192)},
      "future_field": {"preserved": true}
    })
  }

  fn server(
    responses: Vec<(String, u16, String)>,
  ) -> anyhow::Result<(String, std::thread::JoinHandle<anyhow::Result<()>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let server = std::thread::spawn(move || -> anyhow::Result<()> {
      for (expected, status, body) in responses {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
          match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error)
              if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
              std::thread::sleep(Duration::from_millis(5))
            }
            Err(error) => return Err(error.into()),
          }
        };
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
          let mut buffer = [0; 1024];
          let count = stream.read(&mut buffer)?;
          ensure!(count > 0, "incomplete HTTP request");
          request.extend_from_slice(&buffer[.. count]);
        }
        let request = String::from_utf8(request)?;
        assert_eq!(request.split_whitespace().nth(1), Some(expected.as_str()));
        write!(
          stream,
          "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: \
           {}\r\nConnection: close\r\n\r\n{body}",
          body.len()
        )?;
      }
      Ok(())
    });
    Ok((format!("http://{address}"), server))
  }

  #[test]
  fn tables_preserve_all_shards_and_full_metadata() -> anyhow::Result<()> {
    let original = record("shop");
    let catalog = Catalog::new(
      "http://leader".into(),
      vec![sonic_rs::from_value(&original)?],
    )?;
    let record = &catalog.records[0];
    let tables = record.tables();
    assert_eq!(
      tables.iter().map(|table| table.name).collect::<Vec<_>>(),
      ["tasks", "users"]
    );
    assert_eq!(tables[1].initial_replicas, 3);
    assert_eq!(tables[1].shards.len(), 2);
    assert_eq!(tables[1].shards[0].1.end.as_deref(), Some("m"));
    assert_eq!(tables[1].shards[1].1.start.as_deref(), Some("m"));
    assert_eq!(record.migration_count("migrations"), 0);
    assert!(record.json().len() > 8192);
    assert_eq!(sonic_rs::from_str::<Value>(&record.json())?, original);
    Ok(())
  }

  #[test]
  fn invalid_catalogs_fail_and_empty_catalogs_remain_distinct() -> anyhow::Result<()> {
    let invalids = [
      vec![record("shop"), record("shop")],
      vec![{
        let mut value = record("shop");
        value["version"] = 0.into();
        value
      }],
      vec![{
        let mut value = record("shop");
        value["layout"]["groups"] = Value::new();
        value
      }],
      vec![{
        let mut value = record("shop");
        value["topology"]["groups"]["users"]["collection"] = "missing".into();
        value
      }],
    ];
    for values in invalids {
      let records = values
        .into_iter()
        .map(|value| sonic_rs::from_value(&value))
        .collect::<Result<Vec<_>, _>>()?;
      assert!(Catalog::new("http://leader".into(), records).is_err());
    }
    assert!(
      Catalog::new("http://leader".into(), Vec::new())?
        .records
        .is_empty()
    );
    Ok(())
  }

  #[test]
  fn http_metadata_fails_over_followers_and_preserves_proxy_paths() -> anyhow::Result<()> {
    let expected = sonic_rs::json!([record("shop")]);
    let (base, server) = server(vec![
      ("/follower/proxy/metadata".into(), 503, "not leader".into()),
      (
        "/invalid/proxy/metadata".into(),
        200,
        "[{\"cluster_id\":\"broken\"}]".into(),
      ),
      ("/leader/proxy/metadata".into(), 200, expected.to_string()),
    ])?;
    let nodes = ["follower", "invalid", "leader"].map(|name| format!("{base}/{name}/proxy/"));
    let client = Client::new(nodes.into(), Duration::from_secs(5))?;
    let catalog = tokio::runtime::Runtime::new()?.block_on(client.metadata())?;
    assert_eq!(catalog.source, format!("{base}/leader/proxy"));
    assert_eq!(sonic_rs::to_value(&catalog.records)?, expected);
    server.join().unwrap()?;
    Ok(())
  }

  #[test]
  fn http_metadata_unavailable_is_an_error() -> anyhow::Result<()> {
    let (base, server) = server(vec![("/metadata".into(), 503, "no quorum".into())])?;
    let client = Client::new(vec![base.clone()], Duration::from_secs(5))?;
    let result = tokio::runtime::Runtime::new()?.block_on(client.metadata());
    let error = result
      .err()
      .context("unavailable metadata was treated as an empty catalog")?;
    assert!(error.to_string().contains(&base));
    server.join().unwrap()?;
    Ok(())
  }
}
