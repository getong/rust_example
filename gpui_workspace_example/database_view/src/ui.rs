use std::{sync::Arc, time::Duration};

use database_view::catalog::{Catalog, CollectionId, FieldSpec, SearchResult};
use gpui::{prelude::*, *};
use gpui_kit::component::{
  ActiveTheme as _, Disableable as _, StyledExt as _,
  button::{Button, ButtonVariants as _},
  input::{Input, InputEvent, InputState},
  table::{Column, DataTable, TableDelegate, TableState},
};
use gpui_router::{NavLink, Outlet, Route, Routes};
use serde_json::{Map, Value};
use tokio::runtime::Handle;

const PAGE_SIZE: usize = 15;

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
  id: CollectionId,
  runtime: Handle,
  catalog: Option<Arc<Catalog>>,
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
  fn new(id: CollectionId, runtime: Handle, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let input =
      cx.new(|cx| InputState::new(window, cx).placeholder("模糊搜索，如 stu；也可输入字段表达式…"));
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
      catalog: None,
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
    let Some(catalog) = self.catalog.clone() else {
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
        .spawn_blocking(move || catalog.collection(id)?.search(&text, offset, PAGE_SIZE))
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
      "查询失败，请修正表达式后重试。".to_owned()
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
              .disabled(self.catalog.is_none())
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
}

impl DatabaseView {
  pub fn new(runtime: Handle, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let pages = CollectionId::ALL
      .into_iter()
      .map(|id| cx.new(|cx| CollectionPage::new(id, runtime.clone(), window, cx)))
      .collect();
    let mut view = Self {
      runtime,
      catalog: None,
      pages,
      error: None,
      initializing: false,
    };
    view.initialize(cx);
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
                page.catalog = Some(catalog.clone());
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

  fn overview(catalog: Option<&Catalog>, cx: &App) -> AnyElement {
    let mut page = div()
      .flex()
      .flex_col()
      .gap_5()
      .child(div().text_2xl().font_semibold().child("数据概览"))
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
    let mut route = Route::new()
      .path("/")
      .element(move |_, cx| {
        browser_layout(Outlet::new(), initializing, error.clone(), view.clone(), cx)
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
      let path = page.read(cx).id.path().trim_start_matches('/');
      let page = page.clone();
      route = route.child(Route::new().path(path).element(move |_, _| page.clone()));
    }
    route = route.child(Route::new().path("{*not_match}").element(|_, _| {
      div()
        .child("页面不存在。")
        .child(NavLink::new().to("/").child("返回概览"))
    }));
    Routes::new().basename("/").child(route)
  }
}

fn browser_layout(
  outlet: Outlet,
  initializing: bool,
  error: Option<String>,
  view: WeakEntity<DatabaseView>,
  cx: &App,
) -> AnyElement {
  let mut sidebar = div()
    .flex()
    .flex_col()
    .gap_2()
    .w(px(200.))
    .flex_shrink_0()
    .p_4()
    .border_r_1()
    .border_color(cx.theme().border)
    .child(
      div()
        .px_4()
        .py_3()
        .text_lg()
        .font_semibold()
        .child("Tantivy 浏览器"),
    )
    .child(navigation("/", "数据概览", cx));
  for id in CollectionId::ALL {
    sidebar = sidebar.child(navigation(id.path(), id.name(), cx));
  }
  sidebar = sidebar
    .child(navigation("/schema", "索引 Schema", cx))
    .child(div().flex_1())
    .child(
      div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child("GPUI Kit · Tokio · Tantivy"),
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
          element.child(div().child("正在后台创建索引并写入演示数据…"))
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
                    let _ = view.update(cx, |view, cx| view.initialize(cx));
                  }),
              ),
          )
        })
        .child(div().flex_1().min_h_0().child(outlet)),
    )
    .into_any_element()
}
