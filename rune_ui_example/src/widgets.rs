use std::borrow::Cow;

use rune::{Align, Color, El, TextStyle, col, el, row};
use rune_kit::{Cell, Table, TableColumn, TableStyle};

use crate::{
  app::Dashboard,
  data::{self, CHANNELS, Status},
  theme::{ACCENTS, Theme},
};

pub(crate) fn button(key: &str, label: &str, selected: bool, theme: &Theme) -> El {
  row()
    .key(key)
    .role("button")
    .label(label)
    .focusable(true)
    .h(34.0)
    .px(12.0)
    .center_y()
    .radius(7.0)
    .fill(if selected {
      Color::srgb(ACCENTS[0])
    } else {
      theme.surface
    })
    .border(
      1.0,
      if selected {
        Color::srgb(ACCENTS[0])
      } else {
        theme.line
      },
    )
    .child(
      theme
        .label(label, 12.0, 500.0)
        .color(if selected { Color::WHITE } else { theme.text }),
    )
}

pub(crate) fn badge(label: &str, color: Color, fill: Color) -> El {
  row().px(9.0).py(4.0).radius(6.0).fill(fill).child(
    rune::text(label)
      .font(TextStyle::new(11.0, 500.0))
      .color(color),
  )
}

pub(crate) fn brand(theme: &Theme) -> El {
  let mut bars = row().size(20.0, 22.0).gap(3.0).items_end();
  for height in [10.0, 20.0, 15.0] {
    bars = bars.child(el().size(4.0, height).radius(2.0).fill(Color::WHITE));
  }
  row()
    .center_y()
    .gap(11.0)
    .child(
      el()
        .size(38.0, 38.0)
        .radius(10.0)
        .fill(Color::srgb(ACCENTS[0]))
        .center()
        .child(bars),
    )
    .child(
      col()
        .gap(3.0)
        .child(theme.label("观数", 20.0, 700.0))
        .child(
          theme
            .note("RUNE DATA STUDIO")
            .font(TextStyle::new(9.0, 500.0).tracking(0.7)),
        ),
    )
}

fn mini_bars(color: Color, seed: usize) -> El {
  let mut bars = row().h(20.0).gap(3.0).items_end();
  for index in 0 .. 8 {
    let height = 3.0 + ((index * 7 + seed * 5) % 13) as f32 + index as f32 * 0.5;
    bars = bars.child(
      el()
        .size(4.0, height)
        .radius(1.5)
        .fill(color.alpha(0.35 + index as f32 * 0.08)),
    );
  }
  bars
}

pub(crate) fn metrics(state: &Dashboard, theme: &Theme) -> El {
  let totals = state.totals();
  let cards = [
    (
      "总营收",
      if totals.revenue_cents >= 1_000_000 {
        format!("¥ {:.2} 万", totals.revenue_cents as f64 / 1_000_000.0)
      } else {
        data::money(totals.revenue_cents)
      },
      format!("较上期 {:+.1}%", totals.growth()),
    ),
    (
      "总访问量",
      data::number(totals.visits),
      "当前筛选项目的访问合计".into(),
    ),
    (
      "成交订单",
      data::number(totals.orders),
      "当前筛选项目的订单合计".into(),
    ),
    (
      "整体转化率",
      format!("{:.2}%", totals.conversion()),
      "成交订单 / 总访问量".into(),
    ),
  ];
  let mut metrics = row().w_full().gap(16.0);
  for (index, (label, value, note)) in cards.into_iter().enumerate() {
    let color = Color::srgb(ACCENTS[index]);
    metrics = metrics.child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .padding(14.0)
        .gap(7.0)
        .radius(12.0)
        .fill(theme.surface)
        .border(1.0, theme.line)
        .child(
          row()
            .w_full()
            .center_y()
            .child(theme.note(label))
            .child(el().grow(1.0))
            .child(mini_bars(color, index)),
        )
        .child(
          theme
            .label(value, 25.0, 650.0)
            .font(TextStyle::new(25.0, 650.0).features("'tnum' 1")),
        )
        .child(theme.note(note).color(if index == 0 {
          theme.positive
        } else {
          theme.muted
        })),
    );
  }
  metrics
}

pub(crate) fn data_table(state: &Dashboard, theme: &Theme) -> El {
  if state.visible.is_empty() {
    return col()
      .key("empty-state")
      .w_full()
      .grow(1.0)
      .min_h(0.0)
      .center()
      .gap(12.0)
      .child(theme.label("没有匹配的项目", 18.0, 600.0))
      .child(theme.note("试试其他关键词，或点击「重置」清除筛选。"));
  }
  let style = TableStyle {
    row_height: if state.compact { 32.0 } else { 44.0 },
    header_height: 38.0,
    font: TextStyle::new(12.0, 400.0),
    mono: TextStyle::new(12.0, 400.0).features("'tnum' 1"),
    header_font: TextStyle::new(11.0, 500.0),
    rule: theme.line,
    stripe: theme.soft,
    selected: theme.accent_soft,
    ..TableStyle::from_kit(&theme.kit)
  };
  let accent = theme.accent;
  let muted = theme.muted;
  let soft = theme.soft;
  let positive = theme.positive;
  Table::new(
    |state: &Dashboard| &state.table,
    |state: &mut Dashboard| &mut state.table,
    |state: &Dashboard| state.visible.len(),
    |state: &Dashboard, index| Cow::Borrowed(state.rows[state.visible[index]].id.as_str()),
  )
  .key("campaign-table")
  .name("渠道项目明细")
  .column(
    TableColumn::new("name", "项目名称 / 编号")
      .flex(2.0)
      .min(190.0)
      .sortable(),
  )
  .column(
    TableColumn::new("channel", "渠道")
      .width(100.0)
      .min(85.0)
      .sortable(),
  )
  .column(
    TableColumn::new("owner", "负责人")
      .width(72.0)
      .min(65.0)
      .sortable(),
  )
  .column(
    TableColumn::new("visits", "访问量")
      .flex(1.0)
      .min(80.0)
      .align(Align::End)
      .sortable(),
  )
  .column(
    TableColumn::new("orders", "订单")
      .width(65.0)
      .min(60.0)
      .align(Align::End)
      .sortable(),
  )
  .column(
    TableColumn::new("conversion", "转化率")
      .width(88.0)
      .min(80.0)
      .align(Align::End)
      .sortable(),
  )
  .column(
    TableColumn::new("revenue", "营收 / 元")
      .flex(1.2)
      .min(120.0)
      .align(Align::End)
      .sortable(),
  )
  .column(
    TableColumn::new("target", "目标达成")
      .width(125.0)
      .min(115.0)
      .sortable(),
  )
  .column(
    TableColumn::new("status", "状态")
      .width(85.0)
      .min(80.0)
      .sortable(),
  )
  .cell(move |state: &Dashboard, index, column| {
    let record = &state.rows[state.visible[index]];
    let channel_color = Color::srgb(ACCENTS[record.channel]);
    match column {
      "name" => Cell::el(
        col()
          .gap(3.0)
          .child(
            rune::text(&record.name)
              .font(TextStyle::new(12.0, 500.0))
              .color(accent),
          )
          .child(
            rune::text(&record.id)
              .font(TextStyle::new(9.0, 400.0))
              .color(muted),
          ),
      ),
      "channel" => Cell::el(
        row()
          .center_y()
          .gap(6.0)
          .child(el().size(5.0, 5.0).radius(2.5).fill(channel_color))
          .child(
            rune::text(CHANNELS[record.channel])
              .font(TextStyle::new(11.0, 400.0))
              .color(muted),
          ),
      ),
      "owner" => Cell::text(record.owner).muted(),
      "visits" => Cell::text(data::number(record.visits)).mono(),
      "orders" => Cell::text(data::number(record.orders)).mono(),
      "conversion" => Cell::text(format!("{:.2}%", record.conversion())).mono(),
      "revenue" => Cell::text(data::money(record.revenue_cents)).mono(),
      "target" => {
        let ratio = record.progress();
        Cell::el(
          row()
            .center_y()
            .gap(8.0)
            .child(
              el().size(52.0, 5.0).radius(2.5).fill(soft).child(
                el()
                  .size(52.0 * ratio.min(1.0) as f32, 5.0)
                  .radius(2.5)
                  .fill(channel_color),
              ),
            )
            .child(
              rune::text(format!("{:.0}%", ratio * 100.0))
                .font(TextStyle::new(10.0, 500.0))
                .color(muted),
            ),
        )
      }
      _ => {
        let color = match record.status {
          Status::Active => positive,
          Status::Review => Color::srgb(0xd9a143),
          Status::Paused => muted,
        };
        Cell::el(badge(record.status.label(), color, color.alpha(0.1)))
      }
    }
  })
  .on_sort(|state: &mut Dashboard, column, direction, _| state.sort(column, direction))
  .zebra(true)
  .scroll_wide(true)
  .style(style)
  .build(state, &theme.kit)
  .w_full()
  .grow(1.0)
  .min_h(0.0)
}

pub(crate) fn table_footer(state: &Dashboard, theme: &Theme) -> El {
  let totals = state.totals();
  let selected = state.table.selected_len();
  let summary = if selected == 0 {
    format!(
      "筛选合计  {} 笔订单    {}",
      data::number(totals.orders),
      data::money(totals.revenue_cents)
    )
  } else {
    format!(
      "已选合计  {}",
      data::money(state.selected_totals().revenue_cents)
    )
  };
  row()
    .w_full()
    .h(50.0)
    .px(20.0)
    .center_y()
    .gap(14.0)
    .border_sides([1.0, 0.0, 0.0, 0.0], theme.line)
    .child(theme.note(format!(
      "显示 {} / {} 个项目",
      state.visible.len(),
      state.rows.len()
    )))
    .child(
      theme
        .note(format!("已选择 {selected} 项"))
        .color(theme.accent),
    )
    .child(el().grow(1.0))
    .child(theme.label(summary, 12.0, 500.0))
}
