use std::{
  path::{Path, PathBuf},
  sync::Arc,
};

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use surrealkv::{Durability, LSMIterator, Mode, Tree, TreeBuilder};

use crate::records::{FieldKind, FieldSpec, SearchResult};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KvCollectionId {
  Users,
  Orders,
  Settings,
}

impl KvCollectionId {
  pub const ALL: [Self; 3] = [Self::Users, Self::Orders, Self::Settings];

  pub fn name(self) -> &'static str {
    match self {
      Self::Users => "用户",
      Self::Orders => "订单",
      Self::Settings => "配置",
    }
  }

  pub fn path(self) -> &'static str {
    match self {
      Self::Users => "/surrealkv/users",
      Self::Orders => "/surrealkv/orders",
      Self::Settings => "/surrealkv/settings",
    }
  }

  pub fn prefix(self) -> &'static str {
    match self {
      Self::Users => "users/",
      Self::Orders => "orders/",
      Self::Settings => "settings/",
    }
  }

  pub fn description(self) -> &'static str {
    match self {
      Self::Users => "查看用户键值，按键名、姓名、邮箱或角色进行包含匹配。",
      Self::Orders => "查看订单键值，按键名、用户编号、金额或状态进行包含匹配。",
      Self::Settings => "查看配置键值，按键名、配置名称、值或作用域进行包含匹配。",
    }
  }

  pub fn fields(self) -> &'static [FieldSpec] {
    use FieldKind::{Float, Keyword, Text, Unsigned};
    match self {
      Self::Users => &[
        FieldSpec {
          name: "key",
          kind: Keyword,
        },
        FieldSpec {
          name: "id",
          kind: Unsigned,
        },
        FieldSpec {
          name: "name",
          kind: Text,
        },
        FieldSpec {
          name: "email",
          kind: Keyword,
        },
        FieldSpec {
          name: "role",
          kind: Keyword,
        },
      ],
      Self::Orders => &[
        FieldSpec {
          name: "key",
          kind: Keyword,
        },
        FieldSpec {
          name: "id",
          kind: Unsigned,
        },
        FieldSpec {
          name: "user_id",
          kind: Unsigned,
        },
        FieldSpec {
          name: "total",
          kind: Float,
        },
        FieldSpec {
          name: "status",
          kind: Keyword,
        },
        FieldSpec {
          name: "created_at",
          kind: Keyword,
        },
      ],
      Self::Settings => &[
        FieldSpec {
          name: "key",
          kind: Keyword,
        },
        FieldSpec {
          name: "name",
          kind: Text,
        },
        FieldSpec {
          name: "value",
          kind: Text,
        },
        FieldSpec {
          name: "scope",
          kind: Keyword,
        },
        FieldSpec {
          name: "description",
          kind: Text,
        },
      ],
    }
  }

  pub(crate) fn seed_documents(self) -> Vec<Value> {
    match self {
      Self::Users => (0 .. 36)
        .map(|number| {
          let names = ["Alice", "Bob", "Chen", "Diana", "Eric", "Fiona"];
          let name = names[number % names.len()];
          json!({"id": number + 1, "name": format!("{name} {}", number / names.len() + 1),
          "email": format!("{}{}@example.com", name.to_lowercase(), number + 1),
          "role": (["admin", "editor", "viewer"][number % 3])})
        })
        .collect(),
      Self::Orders => (0 .. 30)
        .map(|number| {
          json!({
            "id": number + 1, "user_id": number % 36 + 1,
            "total": 59.5 + number as f64 * 18.25,
            "status": (["pending", "paid", "shipped", "completed", "cancelled"][number % 5]),
            "created_at": format!("2026-12-{:02}", number % 21 + 1),
          })
        })
        .collect(),
      Self::Settings => {
        let settings = [
          ("theme", "dark", "Display theme"),
          ("language", "zh-CN", "Interface language"),
          ("page_size", "15", "Default page size"),
          ("notifications", "enabled", "Notification preference"),
          ("timezone", "Asia/Shanghai", "Local timezone"),
          ("autosave", "enabled", "Automatic save preference"),
        ];
        (0 .. 24)
          .map(|number| {
            let (name, value, description) = settings[number % settings.len()];
            let scope = ["global", "desktop", "account", "workspace"][number / settings.len()];
            json!({"name": name, "value": value, "scope": scope, "description": description})
          })
          .collect()
      }
    }
  }
}

pub struct KvSummary {
  pub id: KvCollectionId,
  pub count: usize,
}

pub struct KvCatalog {
  tree: Arc<Tree>,
  path: PathBuf,
  summaries: Vec<KvSummary>,
}

impl KvCatalog {
  pub async fn open(path: PathBuf) -> Result<Self> {
    let database_path = path.clone();
    let tree = Arc::new(
      tokio::task::spawn_blocking(move || TreeBuilder::new().with_path(database_path).build())
        .await
        .context("打开 SurrealKV 任务失败")??,
    );
    let result = Self::seed(&tree).await;
    if let Err(error) = result {
      tree
        .close()
        .await
        .context("清理初始化失败的 SurrealKV 存储失败")?;
      return Err(error);
    }
    let mut catalog = Self {
      tree,
      path,
      summaries: Vec::new(),
    };
    let source = catalog.tree.clone();
    catalog.summaries = tokio::task::spawn_blocking(move || {
      KvCollectionId::ALL
        .into_iter()
        .map(|id| {
          Ok(KvSummary {
            id,
            count: Self::scan(&source, id, "", 0, 1)?.total,
          })
        })
        .collect::<Result<Vec<_>>>()
    })
    .await
    .context("统计 SurrealKV 数据失败")??;
    Ok(catalog)
  }

  async fn seed(tree: &Tree) -> Result<()> {
    let mut transaction = tree.begin()?;
    transaction.set_durability(Durability::Immediate);
    for id in KvCollectionId::ALL {
      for (number, document) in id.seed_documents().into_iter().enumerate() {
        let key = format!("{}{:04}", id.prefix(), number + 1);
        if transaction.get(key.as_bytes())?.is_none() {
          transaction.set(key.as_bytes(), &serde_json::to_vec(&document)?)?;
        }
      }
    }
    transaction
      .commit()
      .await
      .context("写入 SurrealKV 演示数据失败")?;
    Ok(())
  }

  pub fn path(&self) -> &Path {
    &self.path
  }

  pub fn summaries(&self) -> &[KvSummary] {
    &self.summaries
  }

  pub fn get(&self, id: KvCollectionId, key: &str) -> Result<Option<Map<String, Value>>> {
    ensure!(
      key.starts_with(id.prefix()) && key.len() > id.prefix().len(),
      "记录键不属于当前键空间"
    );
    let transaction = self.tree.begin_with_mode(Mode::ReadOnly)?;
    transaction
      .get(key.as_bytes())?
      .map(|value| {
        let mut row: Map<String, Value> = serde_json::from_slice(value.as_ref())
          .with_context(|| format!("解析 SurrealKV 记录 {key} 失败"))?;
        row.insert("key".to_owned(), Value::String(key.to_owned()));
        Ok(row)
      })
      .transpose()
  }

  pub fn search(
    &self,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    Self::scan(&self.tree, id, text, offset, limit)
  }

  fn scan(
    tree: &Tree,
    id: KvCollectionId,
    text: &str,
    offset: usize,
    limit: usize,
  ) -> Result<SearchResult> {
    ensure!((1 ..= 100).contains(&limit), "每页数量必须在 1 到 100 之间");
    let end_offset = offset.checked_add(limit).context("分页偏移量过大")?;
    let transaction = tree.begin_with_mode(Mode::ReadOnly)?;
    let end = format!("{}0", id.prefix().trim_end_matches('/'));
    let mut cursor = transaction.range(id.prefix().as_bytes(), end.as_bytes())?;
    cursor.seek_first()?;
    let query = text.trim().to_lowercase();
    let mut total = 0;
    let mut rows = Vec::with_capacity(limit);
    while cursor.valid() {
      let key = String::from_utf8(cursor.key().user_key().to_vec())?;
      let mut row: Map<String, Value> = serde_json::from_slice(cursor.value()?.as_ref())
        .with_context(|| format!("解析 SurrealKV 记录 {key} 失败"))?;
      row.insert("key".to_owned(), Value::String(key));
      let matches = query.is_empty()
        || row.values().any(|value| match value {
          Value::String(value) => value.to_lowercase().contains(&query),
          value => value.to_string().to_lowercase().contains(&query),
        });
      if matches {
        if (offset .. end_offset).contains(&total) {
          rows.push(row);
        }
        total += 1;
      }
      cursor.next()?;
    }
    Ok(SearchResult { total, rows })
  }

  pub async fn close(&self) -> Result<()> {
    self.tree.close().await.context("关闭 SurrealKV 失败")
  }
}
