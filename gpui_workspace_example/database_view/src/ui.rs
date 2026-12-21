use std::{path::Path, sync::Arc, time::Duration};

use database_view::{
  catalog::{Catalog, CollectionId},
  kv_catalog::{KvCatalog, KvCollectionId, KvSummary},
  records::{FieldSpec, SearchResult},
  rocks_catalog::RocksCatalog,
};
use gpui::{prelude::*, *};
use gpui_kit::component::{
  ActiveTheme as _, Disableable as _, StyledExt as _,
  button::{Button, ButtonVariants as _},
  input::{Input, InputEvent, InputState},
  table::{Column, DataTable, TableDelegate, TableState},
};
use gpui_router::{NavLink, Outlet, Redirect, Route, Routes};
use serde_json::{Map, Value};
use tokio::{runtime::Handle, sync::OnceCell};

const PAGE_SIZE: usize = 15;

#[derive(Clone, Copy)]
enum Dataset {
  Tantivy(CollectionId),
  SurrealKv(KvCollectionId),
  RocksDb(KvCollectionId),
}

impl Dataset {
  fn fields(self) -> &'static [FieldSpec] {
    match self {
      Self::Tantivy(id) => id.fields(),
      Self::SurrealKv(id) | Self::RocksDb(id) => id.fields(),
    }
  }

  fn name(self) -> &'static str {
    match self {
      Self::Tantivy(id) => id.name(),
      Self::SurrealKv(id) | Self::RocksDb(id) => id.name(),
    }
  }

  fn path(self) -> &'static str {
    match self {
      Self::Tantivy(id) => id.path(),
      Self::SurrealKv(id) => id.path(),
      Self::RocksDb(KvCollectionId::Users) => "/rocksdb/users",
      Self::RocksDb(KvCollectionId::Orders) => "/rocksdb/orders",
      Self::RocksDb(KvCollectionId::Settings) => "/rocksdb/settings",
    }
  }

  fn description(self) -> &'static str {
    match self {
      Self::Tantivy(id) => id.description(),
      Self::SurrealKv(id) | Self::RocksDb(id) => id.description(),
    }
  }

  fn placeholder(self) -> &'static str {
    match self {
      Self::Tantivy(_) => "模糊搜索，如 stu；也可输入字段表达式…",
      Self::SurrealKv(KvCollectionId::Users) | Self::RocksDb(KvCollectionId::Users) => {
        "筛选键名或值，如 users/0001、Alice…"
      }
      Self::SurrealKv(KvCollectionId::Orders) | Self::RocksDb(KvCollectionId::Orders) => {
        "筛选键名或值，如 orders/0001、paid…"
      }
      Self::SurrealKv(KvCollectionId::Settings) | Self::RocksDb(KvCollectionId::Settings) => {
        "筛选键名或值，如 settings/0001、theme…"
      }
    }
  }
}

#[derive(Clone)]
enum DataSource {
  Tantivy(Arc<Catalog>),
  SurrealKv(Arc<KvCatalog>),
  RocksDb(Arc<RocksCatalog>),
}

impl DataSource {
  fn search(&self, id: Dataset, text: &str, offset: usize) -> anyhow::Result<SearchResult> {
    match (self, id) {
      (Self::Tantivy(catalog), Dataset::Tantivy(id)) => {
        catalog.collection(id)?.search(text, offset, PAGE_SIZE)
      }
      (Self::SurrealKv(catalog), Dataset::SurrealKv(id)) => {
        catalog.search(id, text, offset, PAGE_SIZE)
      }
      (Self::RocksDb(catalog), Dataset::RocksDb(id)) => catalog.search(id, text, offset, PAGE_SIZE),
      _ => anyhow::bail!("数据集合与数据库不匹配"),
    }
  }
}

#[derive(Clone, Copy)]
enum BackendKind {
  Tantivy,
  SurrealKv,
  RocksDb,
}

struct RecordsTable {
  fields: &'static [FieldSpec],
  rows: Vec<Map<String, Value>>,
}

impl RecordsTable {
  fn cell(&self, row: usize, column: usize) -> String {
    let value = self
      .fields
      .get(column)
      .and_then(|field| self.rows.get(row)?.get(field.name));
    match value {
      Some(Value::String(text)) => text.clone(),
      Some(value) => value.to_string(),
      None => String::new(),
    }
  }
}

impl TableDelegate for RecordsTable {
  fn columns_count(&self, _: &App) -> usize {
    self.fields.len()
  }

  fn rows_count(&self, _: &App) -> usize {
    self.rows.len()
  }

  fn column(&self, column: usize, _: &App) -> Column {
    let field = &self.fields[column];
    let width = match field.name {
      "id" => 70.,
      "key" | "email" | "created_at" => 240.,
      "value" => 220.,
      "summary" | "description" | "message" => 380.,
      "title" | "name" => 290.,
      "timestamp" => 230.,
      _ => 150.,
    };
    Column::new(field.name, field.name).width(px(width))
  }

  fn render_td(
    &mut self,
    row: usize,
    column: usize,
    _: &mut Window,
    _: &mut Context<TableState<Self>>,
  ) -> impl IntoElement {
    div().child(self.cell(row, column))
  }

  fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
    Some(self.cell(row, column).into())
  }
}

struct CollectionPage {
  id: Dataset,
  runtime: Handle,
  source: Option<DataSource>,
  input: Entity<InputState>,
  table: Entity<TableState<RecordsTable>>,
  total: usize,
  offset: usize,
  generation: u64,
  loading: bool,
  error: Option<String>,
  query_task: Option<Task<()>>,
  pending_query: Option<tokio::task::AbortHandle>,
  _input_subscription: Subscription,
}

impl CollectionPage {
  fn new(id: Dataset, runtime: Handle, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(id.placeholder()));
    let table = cx.new(|cx| {
      TableState::new(
        RecordsTable {
          fields: id.fields(),
          rows: Vec::new(),
        },
        window,
        cx,
      )
    });
    let subscription = cx.subscribe(&input, |page, _, event, cx| {
      if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
        page.offset = 0;
        page.search(matches!(event, InputEvent::Change), cx);
      }
    });
    Self {
      id,
      runtime,
      source: None,
      input,
      table,
      total: 0,
      offset: 0,
      generation: 0,
      loading: true,
      error: None,
      query_task: None,
      pending_query: None,
      _input_subscription: subscription,
    }
  }

  fn search(&mut self, debounce: bool, cx: &mut Context<Self>) {
    let Some(source) = self.source.clone() else {
      return;
    };
    if let Some(task) = self.pending_query.take() {
      task.abort();
    }
    let text = self.input.read(cx).value().to_string();
    let id = self.id;
    let offset = self.offset;
    self.generation += 1;
    let generation = self.generation;
    self.loading = true;
    self.error = None;
    self.total = 0;
    self.table.update(cx, |table, cx| {
      table.delegate_mut().rows.clear();
      table.refresh(cx);
    });
    let runtime = self.runtime.clone();
    let task = self.runtime.spawn(async move {
      if debounce {
        tokio::time::sleep(Duration::from_millis(200)).await;
      }
      runtime
        .spawn_blocking(move || source.search(id, &text, offset))
        .await
    });
    self.pending_query = Some(task.abort_handle());
    self.query_task = Some(cx.spawn(async move |page, cx| {
      let result = match task.await {
        Ok(Ok(result)) => result.map_err(|error| format!("{error:#}")),
        Ok(Err(error)) | Err(error) => Err(format!("查询任务失败：{error}")),
      };
      let _ = page.update(cx, |page, cx| {
        if page.generation != generation {
          return;
        }
        page.loading = false;
        match result {
          Ok(SearchResult { total, rows }) => {
            page.total = total;
            page.table.update(cx, |table, cx| {
              table.delegate_mut().rows = rows;
              table.refresh(cx);
            });
          }
          Err(error) => page.error = Some(error),
        }
        cx.notify();
      });
    }));
    cx.notify();
  }
}

impl Drop for CollectionPage {
  fn drop(&mut self) {
    if let Some(task) = &self.pending_query {
      task.abort();
    }
  }
}

impl Render for CollectionPage {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let row_count = self.table.read(cx).delegate().rows.len();
    let status = if self.loading {
      "正在查询…".to_owned()
    } else if self.error.is_some() {
      "查询失败，请查看错误提示并重试。".to_owned()
    } else if self.total == 0 {
      "没有匹配记录，清空搜索可查看全部数据。".to_owned()
    } else {
      format!(
        "共 {} 条 · 当前 {}–{} 条",
        self.total,
        self.offset + 1,
        self.offset + row_count
      )
    };
    div()
      .flex()
      .flex_col()
      .size_full()
      .gap_4()
      .child(div().text_2xl().font_semibold().child(self.id.name()))
      .child(
        div()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child(self.id.description()),
      )
      .child(
        div()
          .flex()
          .items_center()
          .gap_3()
          .child(div().flex_1().child(Input::new(&self.input)))
          .child(
            Button::new("search")
              .primary()
              .label("搜索")
              .disabled(self.source.is_none())
              .on_click(cx.listener(|page, _, _, cx| {
                page.offset = 0;
                page.search(false, cx);
              })),
          ),
      )
      .when_some(self.error.clone(), |element, error| {
        element.child(
          div()
            .p_3()
            .rounded_md()
            .bg(cx.theme().muted)
            .text_color(cx.theme().danger)
            .child(error),
        )
      })
      .child(
        div()
          .flex_1()
          .min_h_0()
          .child(DataTable::new(&self.table).bordered(true)),
      )
      .child(
        div()
          .flex()
          .items_center()
          .justify_between()
          .gap_3()
          .child(
            div()
              .text_sm()
              .text_color(cx.theme().muted_foreground)
              .child(status),
          )
          .child(
            div()
              .flex()
              .gap_2()
              .child(
                Button::new("previous")
                  .label("上一页")
                  .disabled(self.loading || self.offset == 0)
                  .on_click(cx.listener(|page, _, _, cx| {
                    page.offset = page.offset.saturating_sub(PAGE_SIZE);
                    page.search(false, cx);
                  })),
              )
              .child(
                Button::new("next")
                  .label("下一页")
                  .disabled(self.loading || self.offset + PAGE_SIZE >= self.total)
                  .on_click(cx.listener(|page, _, _, cx| {
                    page.offset += PAGE_SIZE;
                    page.search(false, cx);
                  })),
              ),
          ),
      )
  }
}

pub struct DatabaseView {
  runtime: Handle,
  catalog: Option<Arc<Catalog>>,
  pages: Vec<Entity<CollectionPage>>,
  error: Option<String>,
  initializing: bool,
  kv_store: Arc<OnceCell<Arc<KvCatalog>>>,
  surreal: Option<Arc<KvCatalog>>,
  surreal_pages: Vec<Entity<CollectionPage>>,
  surreal_error: Option<String>,
  surreal_initializing: bool,
  rocks_store: Arc<OnceCell<Arc<RocksCatalog>>>,
  rocks: Option<Arc<RocksCatalog>>,
  rocks_pages: Vec<Entity<CollectionPage>>,
  rocks_error: Option<String>,
  rocks_initializing: bool,
}

impl DatabaseView {
  pub fn new(
    runtime: Handle,
    kv_store: Arc<OnceCell<Arc<KvCatalog>>>,
    rocks_store: Arc<OnceCell<Arc<RocksCatalog>>>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let pages = CollectionId::ALL
      .into_iter()
      .map(|id| cx.new(|cx| CollectionPage::new(Dataset::Tantivy(id), runtime.clone(), window, cx)))
      .collect();
    let surreal_pages = KvCollectionId::ALL
      .into_iter()
      .map(|id| {
        cx.new(|cx| CollectionPage::new(Dataset::SurrealKv(id), runtime.clone(), window, cx))
      })
      .collect();
    let rocks_pages = KvCollectionId::ALL
      .into_iter()
      .map(|id| cx.new(|cx| CollectionPage::new(Dataset::RocksDb(id), runtime.clone(), window, cx)))
      .collect();
    let mut view = Self {
      runtime,
      catalog: None,
      pages,
      error: None,
      initializing: false,
      kv_store,
      surreal: None,
      surreal_pages,
      surreal_error: None,
      surreal_initializing: false,
      rocks_store,
      rocks: None,
      rocks_pages,
      rocks_error: None,
      rocks_initializing: false,
    };
    view.initialize(cx);
    view.initialize_surreal(cx);
    view.initialize_rocks(cx);
    view
  }

  fn initialize(&mut self, cx: &mut Context<Self>) {
    if self.initializing {
      return;
    }
    self.initializing = true;
    self.error = None;
    let task = self.runtime.spawn(Catalog::initialize());
    cx.spawn(async move |view, cx| {
      let result = match task.await {
        Ok(result) => result.map_err(|error| format!("{error:#}")),
        Err(error) => Err(format!("初始化任务失败：{error}")),
      };
      let _ = view.update(cx, |view, cx| {
        view.initializing = false;
        match result {
          Ok(catalog) => {
            let catalog = Arc::new(catalog);
            for page in &view.pages {
              page.update(cx, |page, cx| {
                page.source = Some(DataSource::Tantivy(catalog.clone()));
                page.search(false, cx);
              });
            }
            view.catalog = Some(catalog);
          }
          Err(error) => {
            for page in &view.pages {
              page.update(cx, |page, cx| {
                page.loading = false;
                page.error = Some(error.clone());
                cx.notify();
              });
            }
            view.error = Some(error);
          }
        }
        cx.notify();
      });
    })
    .detach();
    cx.notify();
  }

  fn initialize_surreal(&mut self, cx: &mut Context<Self>) {
    if self.surreal_initializing {
      return;
    }
    self.surreal_initializing = true;
    self.surreal_error = None;
    for page in &self.surreal_pages {
      page.update(cx, |page, cx| {
        page.loading = true;
        page.error = None;
        cx.notify();
      });
    }
    let store = self.kv_store.clone();
    let path = std::env::var_os("DATABASE_VIEW_SURREALKV_PATH")
      .map(std::path::PathBuf::from)
      .unwrap_or_else(|| {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/surrealkv")
      });
    let task = self.runtime.spawn(async move {
      store
        .get_or_try_init(|| async move { KvCatalog::open(path).await.map(Arc::new) })
        .await
        .cloned()
    });
    cx.spawn(async move |view, cx| {
      let result = match task.await {
        Ok(result) => result.map_err(|error| format!("{error:#}")),
        Err(error) => Err(format!("SurrealKV 初始化任务失败：{error}")),
      };
      let _ = view.update(cx, |view, cx| {
        view.surreal_initializing = false;
        match result {
          Ok(catalog) => {
            for page in &view.surreal_pages {
              page.update(cx, |page, cx| {
                page.source = Some(DataSource::SurrealKv(catalog.clone()));
                page.search(false, cx);
              });
            }
            view.surreal = Some(catalog);
          }
          Err(error) => {
            for page in &view.surreal_pages {
              page.update(cx, |page, cx| {
                page.loading = false;
                page.error = Some(error.clone());
                cx.notify();
              });
            }
            view.surreal_error = Some(error);
          }
        }
        cx.notify();
      });
    })
    .detach();
    cx.notify();
  }

  fn initialize_rocks(&mut self, cx: &mut Context<Self>) {
    if self.rocks_initializing {
      return;
    }
    self.rocks_initializing = true;
    self.rocks_error = None;
    for page in &self.rocks_pages {
      page.update(cx, |page, cx| {
        page.loading = true;
        page.error = None;
        cx.notify();
      });
    }
    let store = self.rocks_store.clone();
    let path = std::env::var_os("DATABASE_VIEW_ROCKSDB_PATH")
      .map(std::path::PathBuf::from)
      .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data/rocksdb"));
    let task = self.runtime.spawn(async move {
      store
        .get_or_try_init(|| async move {
          tokio::task::spawn_blocking(move || RocksCatalog::open(path).map(Arc::new))
            .await
            .map_err(anyhow::Error::from)?
        })
        .await
        .cloned()
    });
    cx.spawn(async move |view, cx| {
      let result = match task.await {
        Ok(result) => result.map_err(|error| format!("{error:#}")),
        Err(error) => Err(format!("RocksDB 初始化任务失败：{error}")),
      };
      let _ = view.update(cx, |view, cx| {
        view.rocks_initializing = false;
        match result {
          Ok(catalog) => {
            for page in &view.rocks_pages {
              page.update(cx, |page, cx| {
                page.source = Some(DataSource::RocksDb(catalog.clone()));
                page.search(false, cx);
              });
            }
            view.rocks = Some(catalog);
          }
          Err(error) => {
            for page in &view.rocks_pages {
              page.update(cx, |page, cx| {
                page.loading = false;
                page.error = Some(error.clone());
                cx.notify();
              });
            }
            view.rocks_error = Some(error);
          }
        }
        cx.notify();
      });
    })
    .detach();
    cx.notify();
  }

  fn kv_overview(
    title: &'static str,
    group_name: &'static str,
    catalog: Option<(&Path, &[KvSummary])>,
    dataset: fn(KvCollectionId) -> Dataset,
    cx: &App,
  ) -> AnyElement {
    let mut page = div()
      .flex()
      .flex_col()
      .gap_5()
      .child(
        div()
          .text_2xl()
          .font_semibold()
          .child(format!("{title} 数据概览")),
      )
      .child(
        div()
          .text_color(cx.theme().muted_foreground)
          .child("使用左侧子页面查看用户、订单和配置键值。"),
      );
    if let Some((path, summaries)) = catalog {
      let total: usize = summaries.iter().map(|summary| summary.count).sum();
      page = page.child(div().text_lg().child(format!(
        "{} 个{group_name} · {total} 条记录",
        summaries.len()
      )));
      for summary in summaries {
        page = page.child(
          NavLink::new()
            .to(dataset(summary.id).path())
            .element_id(format!("{title}-overview-{}", summary.id.prefix()))
            .child(
              div()
                .p_5()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted)
                .child(div().text_lg().font_semibold().child(format!(
                  "{} · {} 条",
                  summary.id.name(),
                  summary.count
                )))
                .child(
                  div()
                    .mt_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary.id.description()),
                ),
            ),
        );
      }
      page = page.child(
        div()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child(format!(
            "存储位置：{}。已有数据会在下次启动时保留，筛选按键名或值进行包含匹配。",
            path.display()
          )),
      );
    }
    page.into_any_element()
  }

  fn overview(catalog: Option<&Catalog>, cx: &App) -> AnyElement {
    let mut page = div()
      .flex()
      .flex_col()
      .gap_5()
      .child(div().text_2xl().font_semibold().child("Tantivy 数据概览"))
      .child(
        div()
          .text_color(cx.theme().muted_foreground)
          .child("使用左侧导航浏览三个独立的 Tantivy 索引。"),
      );
    if let Some(catalog) = catalog {
      let total: u64 = catalog
        .collections()
        .iter()
        .map(|collection| collection.count())
        .sum();
      page = page.child(div().text_lg().child(format!(
        "{} 个索引 · {total} 条记录",
        catalog.collections().len()
      )));
      for collection in catalog.collections() {
        page = page.child(
          NavLink::new()
            .to(collection.id.path())
            .element_id(format!("overview-{}", collection.id.path()))
            .child(
              div()
                .p_5()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted)
                .child(div().text_lg().font_semibold().child(format!(
                  "{} · {} 条",
                  collection.id.name(),
                  collection.count()
                )))
                .child(
                  div()
                    .mt_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(collection.id.description()),
                ),
            ),
        );
      }
      page = page.child(
        div()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child(
            "演示数据使用内存索引，每次启动重新生成。TEXT 字段使用默认分词器，STRING \
             字段区分大小写并精确匹配。",
          ),
      );
    }
    page.into_any_element()
  }

  fn schemas(catalog: Option<&Catalog>, cx: &App) -> AnyElement {
    let mut page = div()
      .id("schema-scroll")
      .overflow_y_scroll()
      .flex()
      .flex_col()
      .gap_5()
      .size_full()
      .child(div().text_2xl().font_semibold().child("索引 Schema"))
      .child(
        div()
          .text_sm()
          .text_color(cx.theme().muted_foreground)
          .child(
            "每个集合拥有独立 schema；所有字段均建立索引并保存原始值，数值字段同时启用 FAST。",
          ),
      );
    if let Some(catalog) = catalog {
      for collection in catalog.collections() {
        let mut section = div()
          .p_4()
          .rounded_lg()
          .border_1()
          .border_color(cx.theme().border)
          .child(
            div()
              .mb_3()
              .text_lg()
              .font_semibold()
              .child(collection.id.name()),
          );
        for (_, field) in collection.schema().fields() {
          let kind = collection
            .id
            .fields()
            .iter()
            .find(|spec| spec.name == field.name())
            .map(|spec| spec.kind.label())
            .unwrap_or("UNKNOWN");
          section = section.child(
            div()
              .flex()
              .gap_4()
              .py_2()
              .child(div().w(px(160.)).child(field.name().to_owned()))
              .child(
                div()
                  .w(px(100.))
                  .text_color(cx.theme().muted_foreground)
                  .child(kind),
              )
              .child(format!(
                "indexed={}  stored={}  fast={}",
                field.is_indexed(),
                field.is_stored(),
                field.is_fast()
              )),
          );
        }
        page = page.child(section);
      }
    }
    page.into_any_element()
  }
}

fn navigation(path: &'static str, name: &'static str, cx: &App) -> NavLink {
  NavLink::new()
    .to(path)
    .end(true)
    .w_full()
    .px_4()
    .py_3()
    .rounded_md()
    .text_color(cx.theme().muted_foreground)
    .active(|style| {
      style
        .bg(cx.theme().accent)
        .text_color(cx.theme().accent_foreground)
    })
    .child(name)
}

impl Render for DatabaseView {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let overview_catalog = self.catalog.clone();
    let schema_catalog = self.catalog.clone();
    let initializing = self.initializing;
    let error = self.error.clone();
    let view = cx.weak_entity();
    let mut tantivy = Route::new()
      .path("tantivy")
      .element(move |_, cx| {
        browser_layout(
          Outlet::new(),
          BackendKind::Tantivy,
          initializing,
          error.clone(),
          view.clone(),
          cx,
        )
      })
      .child(
        Route::new()
          .index()
          .element(move |_, cx| Self::overview(overview_catalog.as_deref(), cx)),
      )
      .child(
        Route::new()
          .path("schema")
          .element(move |_, cx| Self::schemas(schema_catalog.as_deref(), cx)),
      );
    for page in &self.pages {
      let path = page
        .read(cx)
        .id
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default();
      let page = page.clone();
      tantivy = tantivy.child(Route::new().path(path).element(move |_, _| page.clone()));
    }
    let surreal_catalog = self.surreal.clone();
    let surreal_initializing = self.surreal_initializing;
    let surreal_error = self.surreal_error.clone();
    let view = cx.weak_entity();
    let mut surreal = Route::new()
      .path("surrealkv")
      .element(move |_, cx| {
        browser_layout(
          Outlet::new(),
          BackendKind::SurrealKv,
          surreal_initializing,
          surreal_error.clone(),
          view.clone(),
          cx,
        )
      })
      .child(Route::new().index().element(move |_, cx| {
        Self::kv_overview(
          "SurrealKV",
          "键空间",
          surreal_catalog
            .as_ref()
            .map(|catalog| (catalog.path(), catalog.summaries())),
          Dataset::SurrealKv,
          cx,
        )
      }));
    for page in &self.surreal_pages {
      let path = page
        .read(cx)
        .id
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default();
      let page = page.clone();
      surreal = surreal.child(Route::new().path(path).element(move |_, _| page.clone()));
    }
    let rocks_catalog = self.rocks.clone();
    let rocks_initializing = self.rocks_initializing;
    let rocks_error = self.rocks_error.clone();
    let view = cx.weak_entity();
    let mut rocks = Route::new()
      .path("rocksdb")
      .element(move |_, cx| {
        browser_layout(
          Outlet::new(),
          BackendKind::RocksDb,
          rocks_initializing,
          rocks_error.clone(),
          view.clone(),
          cx,
        )
      })
      .child(Route::new().index().element(move |_, cx| {
        Self::kv_overview(
          "RocksDB",
          "列族",
          rocks_catalog
            .as_ref()
            .map(|catalog| (catalog.path(), catalog.summaries())),
          Dataset::RocksDb,
          cx,
        )
      }));
    for page in &self.rocks_pages {
      let path = page
        .read(cx)
        .id
        .path()
        .rsplit('/')
        .next()
        .unwrap_or_default();
      let page = page.clone();
      rocks = rocks.child(Route::new().path(path).element(move |_, _| page.clone()));
    }
    let mut route = Route::new()
      .path("/")
      .element(|_, cx| database_layout(Outlet::new(), cx))
      .child(
        Route::new()
          .index()
          .element(|_, _| Redirect::to("/tantivy")),
      )
      .child(tantivy)
      .child(surreal)
      .child(rocks)
      .child(Route::new().path("{*not_match}").element(|_, _| {
        div()
          .p_6()
          .child("页面不存在。")
          .child(NavLink::new().to("/tantivy").child("返回概览"))
      }));
    for id in CollectionId::ALL {
      let old_path = id.path().rsplit('/').next().unwrap_or_default();
      route = route.child(
        Route::new()
          .path(old_path)
          .element(move |_, _| Redirect::to(id.path())),
      );
    }
    route = route.child(
      Route::new()
        .path("schema")
        .element(|_, _| Redirect::to("/tantivy/schema")),
    );
    Routes::new().basename("/").child(route)
  }
}

fn browser_layout(
  outlet: Outlet,
  backend: BackendKind,
  initializing: bool,
  error: Option<String>,
  view: WeakEntity<DatabaseView>,
  cx: &App,
) -> AnyElement {
  let (title, overview_path, loading_text) = match backend {
    BackendKind::Tantivy => (
      "Tantivy",
      "/tantivy",
      "正在创建 Tantivy 索引并写入演示数据…",
    ),
    BackendKind::SurrealKv => (
      "SurrealKV",
      "/surrealkv",
      "正在打开 SurrealKV 并加载本地数据…",
    ),
    BackendKind::RocksDb => ("RocksDB", "/rocksdb", "正在打开 RocksDB 并加载本地数据…"),
  };
  let mut sidebar = div()
    .flex()
    .flex_col()
    .gap_2()
    .w(px(200.))
    .flex_shrink_0()
    .p_4()
    .border_r_1()
    .border_color(cx.theme().border)
    .child(div().px_4().py_3().text_lg().font_semibold().child(title))
    .child(navigation(overview_path, "数据概览", cx));
  match backend {
    BackendKind::Tantivy => {
      for id in CollectionId::ALL {
        sidebar = sidebar.child(navigation(id.path(), id.name(), cx));
      }
      sidebar = sidebar.child(navigation("/tantivy/schema", "索引 Schema", cx));
    }
    BackendKind::SurrealKv => {
      for id in KvCollectionId::ALL {
        sidebar = sidebar.child(navigation(id.path(), id.name(), cx));
      }
    }
    BackendKind::RocksDb => {
      for id in KvCollectionId::ALL {
        sidebar = sidebar.child(navigation(Dataset::RocksDb(id).path(), id.name(), cx));
      }
    }
  }
  sidebar = sidebar.child(div().flex_1()).child(
    div()
      .text_xs()
      .text_color(cx.theme().muted_foreground)
      .child("GPUI Kit · Tokio"),
  );
  div()
    .flex()
    .size_full()
    .bg(cx.theme().background)
    .text_color(cx.theme().foreground)
    .child(sidebar)
    .child(
      div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .p_6()
        .gap_4()
        .when(initializing, |element| {
          element.child(div().child(loading_text))
        })
        .when_some(error, |element, error| {
          element.child(
            div()
              .flex()
              .flex_col()
              .gap_3()
              .child(div().text_color(cx.theme().danger).child(error))
              .child(
                Button::new("retry")
                  .label("重新初始化")
                  .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |view, cx| match backend {
                      BackendKind::Tantivy => view.initialize(cx),
                      BackendKind::SurrealKv => view.initialize_surreal(cx),
                      BackendKind::RocksDb => view.initialize_rocks(cx),
                    });
                  }),
              ),
          )
        })
        .child(div().flex_1().min_h_0().child(outlet)),
    )
    .into_any_element()
}

fn database_layout(outlet: Outlet, cx: &App) -> AnyElement {
  div()
    .flex()
    .flex_col()
    .size_full()
    .bg(cx.theme().background)
    .text_color(cx.theme().foreground)
    .child(
      div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_4()
        .px_6()
        .py_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().font_semibold().child("数据库浏览器"))
        .child(
          div()
            .w(px(120.))
            .child(navigation("/tantivy", "Tantivy", cx).end(false)),
        )
        .child(
          div()
            .w(px(140.))
            .child(navigation("/surrealkv", "SurrealKV", cx).end(false)),
        )
        .child(
          div()
            .w(px(130.))
            .child(navigation("/rocksdb", "RocksDB", cx).end(false)),
        ),
    )
    .child(div().flex_1().min_h_0().child(outlet))
    .into_any_element()
}
