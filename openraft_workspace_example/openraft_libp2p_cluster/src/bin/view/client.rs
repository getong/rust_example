use std::{
  collections::{BTreeMap, BTreeSet},
  time::Duration,
};

use anyhow::{Context as _, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::metadata::{Catalog, MetadataRecord};

#[path = "../../http_client.rs"]
mod http_client;
use http_client::JsonResponseExt;

#[path = "../../browser_protocol.rs"]
pub mod protocol;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Shard {
  pub collection: String,
  pub start: Option<String>,
  pub end: Option<String>,
  pub replicas: BTreeMap<String, sonic_rs::Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Topology {
  pub version: u64,
  pub groups: BTreeMap<String, Shard>,
}

#[derive(Debug, Deserialize)]
struct NodeTopology {
  ok: bool,
  node_id: String,
  local_groups: Vec<String>,
  topology: Option<Topology>,
}

#[derive(Clone)]
pub struct Host {
  pub node_id: String,
  pub url: String,
  pub groups: Vec<String>,
}

pub struct Snapshot {
  pub topology: Topology,
  pub hosts: Vec<Host>,
  pub warnings: Vec<String>,
}

impl Snapshot {
  pub fn hosts_for(&self, group_id: &str) -> Vec<Host> {
    let Some(shard) = self.topology.groups.get(group_id) else {
      return Vec::new();
    };
    self
      .hosts
      .iter()
      .filter(|host| {
        shard.replicas.contains_key(&host.node_id)
          && host.groups.iter().any(|group| group == group_id)
      })
      .cloned()
      .collect()
  }
}

#[derive(Clone)]
pub struct Client {
  http: reqwest::Client,
  nodes: Vec<String>,
}

impl Client {
  pub fn new(nodes: Vec<String>, timeout: Duration) -> anyhow::Result<Self> {
    ensure!(!nodes.is_empty(), "至少指定一个节点 HTTP 地址");
    for node in &nodes {
      let url = reqwest::Url::parse(node).context("无效的 --node 地址")?;
      ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        "--node 需要 http:// 或 https:// 地址"
      );
      ensure!(
        url.query().is_none() && url.fragment().is_none(),
        "--node 不能包含查询或片段"
      );
    }
    Ok(Self {
      http: openraft_libp2p_cluster::http_client::authenticated_client_builder()?
        .timeout(timeout)
        .build()?,
      nodes,
    })
  }

  pub async fn metadata(&self) -> anyhow::Result<Catalog> {
    let mut failures = Vec::new();
    for node in &self.nodes {
      let source = node.trim_end_matches('/');
      let result = async {
        let records = self
          .http
          .get(format!("{source}/metadata"))
          .send()
          .await?
          .error_for_status()?
          .sonic_json::<Vec<MetadataRecord>>()
          .await?;
        Catalog::new(source.to_owned(), records)
      }
      .await;
      match result {
        Ok(catalog) => return Ok(catalog),
        Err(error) => failures.push(format!("{source}: {error:#}")),
      }
    }
    bail!("中心元数据读取失败：{}", failures.join("; "))
  }

  pub async fn discover(&self) -> anyhow::Result<Snapshot> {
    let mut tasks = tokio::task::JoinSet::new();
    for node in &self.nodes {
      let http = self.http.clone();
      let node = node.trim_end_matches('/').to_owned();
      tasks.spawn(async move {
        let response = async {
          http
            .get(format!("{node}/shards/topology"))
            .send()
            .await?
            .error_for_status()?
            .sonic_json::<NodeTopology>()
            .await
        }
        .await;
        (node, response)
      });
    }
    let mut hosts = Vec::new();
    let mut warnings = Vec::new();
    let mut newest: Option<Topology> = None;
    while let Some(result) = tasks.join_next().await {
      let (url, response) = result.context("拓扑查询任务失败")?;
      match response {
        Ok(response) if response.ok && response.topology.is_some() => {
          if let Some(topology) = response.topology
            && newest
              .as_ref()
              .is_none_or(|current| topology.version > current.version)
          {
            newest = Some(topology);
          }
          hosts.push(Host {
            node_id: response.node_id,
            url,
            groups: response.local_groups,
          });
        }
        Ok(_) => warnings.push(format!("{url}: 拓扑尚未就绪")),
        Err(error) => warnings.push(format!("{url}: {error}")),
      }
    }
    hosts.sort_by(|left, right| left.url.cmp(&right.url));
    let mut seen = BTreeSet::new();
    hosts.retain(|host| seen.insert(host.node_id.clone()));
    let Some(topology) = newest else {
      bail!("无法获取分片拓扑：{}", warnings.join("; "));
    };
    Ok(Snapshot {
      topology,
      hosts,
      warnings,
    })
  }

  pub async fn page(
    &self,
    host: &Host,
    group_id: &str,
    cf: &str,
    prefix: &str,
    cursor: Option<&str>,
  ) -> anyhow::Result<protocol::Page> {
    let mut url = reqwest::Url::parse(&format!("{}/rocksdb/entries", host.url))?;
    {
      let mut query = url.query_pairs_mut();
      query
        .append_pair("group_id", group_id)
        .append_pair("cf", cf)
        .append_pair("prefix", prefix);
      if let Some(cursor) = cursor {
        query.append_pair("cursor", cursor);
      }
    }
    let page = self
      .http
      .get(url)
      .send()
      .await?
      .error_for_status()?
      .sonic_json::<protocol::Page>()
      .await?;
    ensure!(
      page.group_id == group_id && page.column_family == cf,
      "服务端返回了其他分片或列族的数据"
    );
    Ok(page)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn http_pages_preserve_physical_group_prefix_and_opaque_cursor() -> anyhow::Result<()> {
    use std::io::{Read as _, Write as _};

    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let server = std::thread::spawn(move || -> anyhow::Result<()> {
      for request_index in 0 .. 3 {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut request = Vec::new();
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
          let mut buffer = [0; 1024];
          let count = stream.read(&mut buffer)?;
          ensure!(count > 0, "incomplete HTTP request");
          request.extend_from_slice(&buffer[.. count]);
        }
        let request = String::from_utf8(request)?;
        let path = request.split_whitespace().nth(1).unwrap();
        let url = reqwest::Url::parse(&format!("http://localhost{path}"))?;
        let body = if request_index == 0 {
          assert_eq!(url.path(), "/proxy/shards/topology");
          sonic_rs::json!({
            "ok": true, "node_id": "replica", "local_groups": ["users-s1"],
            "topology": {"version": 2, "groups": {
              "users-s1": {"collection": "users", "start": "m", "end": null, "replicas": {"replica": {}}}
            }}
          })
        } else {
          assert_eq!(url.path(), "/proxy/rocksdb/entries");
          let query: BTreeMap<_, _> = url.query_pairs().into_owned().collect();
          assert_eq!(query["group_id"], "users-s1");
          assert_eq!(query["prefix"], "m中文&+");
          assert_eq!(query["cf"], "sm_data");
          if request_index == 2 {
            assert_eq!(query["cursor"], "opaque_-");
          } else {
            assert!(!query.contains_key("cursor"));
          }
          sonic_rs::json!({
            "group_id": "users-s1", "column_family": "sm_data", "column_families": ["sm_data"],
            "rows": [{"key": "m中文&+001", "key_bytes": 13, "value_bytes": 15,
              "value": {"kind": "json", "data": {"active": true}}}],
            "next": if request_index == 1 { Some("opaque_-") } else { None }
          })
        };
        let body = sonic_rs::to_string(&body)?;
        write!(
          stream,
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: \
           close\r\n\r\n{}",
          body.len(),
          body
        )?;
      }
      Ok(())
    });
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
      let client = Client::new(
        vec![format!("http://{address}/proxy")],
        Duration::from_secs(5),
      )?;
      let snapshot = client.discover().await?;
      let host = &snapshot.hosts_for("users-s1")[0];
      let first = client
        .page(host, "users-s1", "sm_data", "m中文&+", None)
        .await?;
      assert!(
        matches!(&first.rows[0].value, protocol::CellValue::Json(value) if value["active"] == true)
      );
      let next = client
        .page(
          host,
          "users-s1",
          "sm_data",
          "m中文&+",
          first.next.as_deref(),
        )
        .await?;
      assert!(next.next.is_none());
      anyhow::Ok(())
    })?;
    server.join().unwrap()?;
    Ok(())
  }

  #[test]
  fn physical_shards_only_use_their_available_replicas() {
    let topology: Topology = sonic_rs::from_value(&sonic_rs::json!({
            "version": 4,
            "groups": {
                "users": {"collection": "users", "start": null, "end": "m", "replicas": {"a": {}}},
                "users-s1": {"collection": "users", "start": "m", "end": null, "replicas": {"b": {}, "c": {}}}
            }
        })).unwrap();
    let snapshot = Snapshot {
      topology,
      hosts: vec![
        Host {
          node_id: "a".into(),
          url: "http://a".into(),
          groups: vec!["users".into(), "users-s1".into()],
        },
        Host {
          node_id: "b".into(),
          url: "http://b".into(),
          groups: vec!["users-s1".into()],
        },
        Host {
          node_id: "c".into(),
          url: "http://c".into(),
          groups: vec![],
        },
      ],
      warnings: vec![],
    };
    assert_eq!(snapshot.hosts_for("users")[0].node_id, "a");
    let split = snapshot.hosts_for("users-s1");
    assert_eq!(split.len(), 1);
    assert_eq!(split[0].node_id, "b");
    assert!(snapshot.hosts_for("missing").is_empty());
  }
}
