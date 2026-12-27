use rune::{Cx, El, TextEdit, col, el, row};
use rune_kit::{SortDir, TableState, TextInput};

use crate::{
  data::{self, CHANNELS, Period, Record, Status, Totals},
  theme::Theme,
  widgets,
};

pub(crate) struct Dashboard {
  pub(crate) dark: bool,
  pub(crate) period: Period,
  pub(crate) revision: u32,
  pub(crate) rows: Vec<Record>,
  pub(crate) visible: Vec<usize>,
  pub(crate) table: TableState,
  pub(crate) search: TextEdit,
  pub(crate) channel: Option<usize>,
  pub(crate) status: Option<Status>,
  pub(crate) compact: bool,
}

impl Default for Dashboard {
  fn default() -> Self {
    let mut table = TableState::new().key("campaign-table").multi_select(true);
    table.set_sort("revenue", SortDir::Descending);
    let mut state = Self {
      dark: false,
      period: Period::default(),
      revision: 0,
      rows: data::demo(Period::default(), 0),
      visible: Vec::new(),
      table,
      search: TextEdit::default(),
      channel: None,
      status: None,
      compact: false,
    };
    state.rebuild();
    state
  }
}

impl Dashboard {
  pub(crate) fn set_period(&mut self, period: Period) {
    self.period = period;
    self.rows = data::demo(period, self.revision);
    self.rebuild();
  }

  pub(crate) fn rebuild(&mut self) {
    let query = self.search.text.trim().to_lowercase();
    self.visible = self
      .rows
      .iter()
      .enumerate()
      .filter_map(|(index, record)| {
        let matches = self.channel.is_none_or(|channel| record.channel == channel)
          && self.status.is_none_or(|status| record.status == status)
          && (query.is_empty()
            || format!(
              "{} {} {} {}",
              record.id, record.name, record.owner, CHANNELS[record.channel]
            )
            .to_lowercase()
            .contains(&query));
        matches.then_some(index)
      })
      .collect();
    if let Some((column, direction)) = self.table.sort() {
      let rows = &self.rows;
      self
        .visible
        .sort_by(|first, second| direction.apply(rows[*first].compare(&rows[*second], column)));
    }
    self.table.clear_selection();
    self.table.clear_cursor();
    self.table.clear_anchor();
  }

  pub(crate) fn totals(&self) -> Totals {
    Totals::from_rows(self.visible.iter().map(|index| &self.rows[*index]))
  }

  pub(crate) fn selected_totals(&self) -> Totals {
    Totals::from_rows(
      self
        .visible
        .iter()
        .map(|index| &self.rows[*index])
        .filter(|record| self.table.is_selected(&record.id)),
    )
  }

  pub(crate) fn sort(&mut self, column: &str, direction: SortDir) {
    let rows = &self.rows;
    self
      .visible
      .sort_by(|first, second| direction.apply(rows[*first].compare(&rows[*second], column)));
  }
}

fn header(state: &Dashboard, theme: &Theme) -> El {
  row()
    .w_full()
    .h(68.0)
    .px(28.0)
    .center_y()
    .gap(12.0)
    .fill(theme.surface)
    .border_sides([0.0, 0.0, 1.0, 0.0], theme.line)
    .child(widgets::brand(theme))
    .child(el().grow(1.0))
    .child(widgets::badge(
      "原生数据工作台",
      theme.accent,
      theme.accent_soft,
    ))
    .child(
      widgets::button(
        "theme-toggle",
        if state.dark {
          "☀  浅色模式"
        } else {
          "◐  深色模式"
        },
        false,
        theme,
      )
      .on_press(|state: &mut Dashboard| state.dark = !state.dark),
    )
}

fn heading(state: &Dashboard, theme: &Theme) -> El {
  let mut periods = row().center_y().gap(6.0);
  for (index, period) in Period::ALL.into_iter().enumerate() {
    periods = periods.child(
      widgets::button(
        &format!("period-{index}"),
        period.label(),
        state.period == period,
        theme,
      )
      .on_press(move |state: &mut Dashboard| state.set_period(period)),
    );
  }
  row()
    .w_full()
    .center_y()
    .gap(16.0)
    .child(
      col()
        .gap(8.0)
        .child(theme.note("WORKSPACE  /  数据分析"))
        .child(theme.label("渠道数据总览", 28.0, 700.0))
        .child(theme.note("从每一次访问到每一笔成交，让增长清晰可见。")),
    )
    .child(el().grow(1.0))
    .child(col().gap(10.0).child(periods).child(theme.note(format!(
      "可复现模拟数据  ·  样本版本 {:02}",
      state.revision + 1
    ))))
}

fn filters(state: &Dashboard, theme: &Theme) -> El {
  let mut channels = row().w_full().center_y().gap(6.0).child(
    widgets::button("channel-all", "全部渠道", state.channel.is_none(), theme).on_press(
      |state: &mut Dashboard| {
        state.channel = None;
        state.rebuild();
      },
    ),
  );
  for (index, channel) in CHANNELS.into_iter().enumerate() {
    channels = channels.child(
      widgets::button(
        &format!("channel-{index}"),
        channel,
        state.channel == Some(index),
        theme,
      )
      .on_press(move |state: &mut Dashboard| {
        state.channel = Some(index);
        state.rebuild();
      }),
    );
  }
  let mut status = row()
    .w_full()
    .center_y()
    .gap(8.0)
    .child(
      TextInput::new(&state.search)
        .placeholder("搜索项目、编号或负责人…")
        .label("搜索渠道数据")
        .width(Some(260.0))
        .height(34.0)
        .clear_button()
        .clear_button_label("清空搜索")
        .on_edit(|state: &mut Dashboard| &mut state.search)
        .on_change(|state: &mut Dashboard, _| state.rebuild())
        .build(&theme.kit)
        .key("search"),
    )
    .child(el().w(8.0))
    .child(theme.note("状态"));
  for (index, (label, filter)) in [
    ("全部", None),
    ("投放中", Some(Status::Active)),
    ("待优化", Some(Status::Review)),
    ("已暂停", Some(Status::Paused)),
  ]
  .into_iter()
  .enumerate()
  {
    status = status.child(
      widgets::button(
        &format!("status-{index}"),
        label,
        state.status == filter,
        theme,
      )
      .on_press(move |state: &mut Dashboard| {
        state.status = filter;
        state.rebuild();
      }),
    );
  }
  status =
    status
      .child(el().grow(1.0))
      .child(
        widgets::button("reset", "重置", false, theme).on_press(|state: &mut Dashboard| {
          state.search = TextEdit::default();
          state.channel = None;
          state.status = None;
          state.rebuild();
        }),
      );
  col().w_full().gap(12.0).child(channels).child(status)
}

pub(crate) fn view(state: &Dashboard, _: &mut Cx<Dashboard>) -> El {
  let theme = Theme::new(state.dark);
  let table_title = row()
    .w_full()
    .center_y()
    .gap(10.0)
    .child(
      col()
        .gap(6.0)
        .child(theme.label("渠道项目明细", 17.0, 650.0))
        .child(theme.note("点击表头排序 · 拖动列边缘调整宽度 · ⌘ / Ctrl + 点击多选")),
    )
    .child(el().grow(1.0))
    .child(
      widgets::button(
        "density",
        if state.compact {
          "舒适行高"
        } else {
          "紧凑行高"
        },
        false,
        &theme,
      )
      .on_press(|state: &mut Dashboard| state.compact = !state.compact),
    )
    .child(
      widgets::button("refresh", "↻  刷新数据", true, &theme).on_press(|state: &mut Dashboard| {
        state.revision = state.revision.wrapping_add(1);
        state.set_period(state.period);
      }),
    );
  let table_card = col()
    .key("data-card")
    .w_full()
    .grow(1.0)
    .min_h(0.0)
    .radius(14.0)
    .fill(theme.surface)
    .border(1.0, theme.line)
    .clip_rounded(14.0)
    .child(
      col()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .child(table_title)
        .child(filters(state, &theme)),
    )
    .child(widgets::data_table(state, &theme))
    .child(widgets::table_footer(state, &theme));
  col()
    .w_full()
    .h_full()
    .fill(theme.page)
    .child(header(state, &theme))
    .child(
      col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(24.0)
        .gap(16.0)
        .child(heading(state, &theme))
        .child(widgets::metrics(state, &theme))
        .child(table_card)
        .child(
          row()
            .w_full()
            .center_y()
            .child(theme.note("RUNE UI  /  原生 Rust · GPU 渲染"))
            .child(el().grow(1.0))
            .child(theme.note("60 个示例项目 · 指标随当前筛选同步 · 示例数据仅用于演示")),
        ),
    )
}
