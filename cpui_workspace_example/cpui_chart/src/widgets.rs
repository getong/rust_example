use cpui::{Align, Font, Sizing, Sort, TableColumn, Ui};

use crate::{data::Dataset, theme::COLORS};

pub(crate) fn metrics(ui: &mut Ui<'_>, data: &Dataset) {
  let cards = [
    (
      "总营收",
      format!("¥ {:.2} 万", data.revenue() / 10000.0),
      format!("较上期 +{:.1}%", data.growth() * 100.0),
    ),
    (
      "总访问量",
      format!("{:.2} 万", data.visits() as f64 / 10000.0),
      "各渠道访问量合计".into(),
    ),
    (
      "成交订单",
      format!("{}", data.orders()),
      "各渠道成交订单合计".into(),
    ),
    (
      "整体转化率",
      format!(
        "{:.2}%",
        data.orders() as f64 / data.visits().max(1) as f64 * 100.0
      ),
      "成交订单 / 总访问量".into(),
    ),
  ];
  let columns = if ui.available_width() >= 1000.0 { 4 } else { 2 };
  ui.grid_cols(columns).gap(16).children(|ui| {
    for (index, (label, value, note)) in cards.iter().enumerate() {
      ui.card().w_fill().p(20).gap(10).rounded(14).children(|ui| {
        ui.row().w_fill().items_center().children(|ui| {
          ui.text(label).text_sm().muted();
          ui.spacer();
          ui.canvas(26, 22).paint(|painter| {
            let color = COLORS[index];
            for bar in 0 .. 4 {
              let height = 7.0 + ((bar + index) % 4) as f32 * 4.0;
              painter.rounded(
                cpui::Rect::new(bar as f32 * 6.0, 22.0 - height, 3.0, height),
                1.5,
                color.alpha(0.75),
              );
            }
          });
        });
        ui.text(value).text_size(29).font_semibold();
        let color = if index == 0 {
          COLORS[1]
        } else {
          ui.theme().muted_foreground
        };
        ui.text(note).text_sm().text_color(color);
      });
    }
  });
}

pub(crate) fn channel_table(ui: &mut Ui<'_>, data: &Dataset, sort: &mut Option<Sort>) {
  ui.card().w_fill().p(22).gap(12).rounded(14).children(|ui| {
    ui.row().w_fill().items_center().children(|ui| {
      ui.heading("渠道数据明细").text_size(17);
      ui.spacer();
      ui.badge("点击表头排序");
    });
    ui.text("与渠道饼图、营收指标使用同一份数据")
      .text_sm()
      .muted();
    let columns = [
      TableColumn::new("渠道").sortable(),
      TableColumn::new("访问量")
        .w(100)
        .align(Align::End)
        .sortable(),
      TableColumn::new("订单").w(78).align(Align::End).sortable(),
      TableColumn::new("营收 / 元")
        .w(116)
        .align(Align::End)
        .sortable(),
      TableColumn::new("占比").w(80).align(Align::End).sortable(),
    ];
    let mut indices: Vec<usize> = (0 .. data.channels.len()).collect();
    if let Some(sorting) = *sort {
      indices.sort_by(|left, right| {
        let left = &data.channels[*left];
        let right = &data.channels[*right];
        sorting.order(match sorting.column {
          1 => left.visits.cmp(&right.visits),
          2 => left.orders.cmp(&right.orders),
          3 | 4 => left.revenue.total_cmp(&right.revenue),
          _ => left.label.cmp(right.label),
        })
      });
    }
    ui.table(&columns, indices.len())
      .h(226)
      .sort(sort)
      .show(|row, index| {
        let channel = &data.channels[indices[index]];
        row.text(channel.label).text_color(channel.color);
        row.text(format_args!("{}", channel.visits));
        row.text(format_args!("{}", channel.orders));
        row.text(format_args!("{:.2}", channel.revenue));
        row.text(format_args!(
          "{:.1}%",
          channel.revenue / data.revenue() * 100.0
        ));
      });
  });
}

pub(crate) fn brand(ui: &mut Ui<'_>) {
  ui.canvas(38, 38).paint(|painter| {
    painter.rounded(cpui::Rect::new(0.0, 0.0, 38.0, 38.0), 11.0, COLORS[0]);
    for (index, height) in [10.0, 21.0, 15.0].into_iter().enumerate() {
      painter.rounded(
        cpui::Rect::new(10.0 + index as f32 * 7.0, 28.0 - height, 4.0, height),
        2.0,
        cpui::Color::hex(0xffffff),
      );
    }
  });
  ui.column().gap(2).children(|ui| {
    ui.text("观数").text_size(21).font_semibold();
    ui.text("CHART STUDIO").text_size(10).muted();
  });
}

pub(crate) fn footer(ui: &mut Ui<'_>) {
  let foreground = ui.theme().muted_foreground;
  ui.canvas(Sizing::FILL, 28).paint(|painter| {
    painter.text(
      Font::ui(11.0),
      (0.0, 6.0),
      "CPUI 0.3 · 原生 Rust / CPU 绘制 · 示例数据仅用于演示",
      foreground,
    );
  });
}
