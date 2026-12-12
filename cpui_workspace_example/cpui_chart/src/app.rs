use cpui::{App, Appearance, Sort, Ui};

use crate::{
  charts::{Category, ChartKind},
  data::{Dataset, Period},
  widgets,
};

pub(crate) struct Dashboard {
  pub(crate) period: Period,
  pub(crate) category: Category,
  pub(crate) dark: bool,
  revision: u32,
  pub(crate) data: Dataset,
  pub(crate) sort: Option<Sort>,
}

impl Default for Dashboard {
  fn default() -> Self {
    Self {
      period: Period::default(),
      category: Category::default(),
      dark: false,
      revision: 0,
      data: Dataset::demo(Period::default(), 0),
      sort: Some(Sort::descending(3)),
    }
  }
}

impl Dashboard {
  fn header(&mut self, ui: &mut Ui<'_>) {
    let surface = ui.theme().surface;
    let border = ui.theme().border;
    ui.row()
      .w_fill()
      .px(28)
      .py(18)
      .gap(12)
      .items_center()
      .bg(surface)
      .border(1, border)
      .children(|ui| {
        widgets::brand(ui);
        ui.spacer();
        ui.badge("交互式图表集").primary();
        if ui
          .button(if self.dark {
            "浅色模式"
          } else {
            "深色模式"
          })
          .outline()
          .clicked()
        {
          self.dark = !self.dark;
          ui.set_appearance(if self.dark {
            Appearance::Dark
          } else {
            Appearance::Light
          });
        }
      });
  }

  fn controls(&mut self, ui: &mut Ui<'_>) {
    ui.flow().w_fill().gap(8).items_center().children(|ui| {
      ui.text("统计周期").text_sm().muted();
      for period in Period::ALL {
        let button = ui.button(period.label());
        let clicked = if self.period == period {
          button.primary().clicked()
        } else {
          button.outline().clicked()
        };
        if clicked {
          self.period = period;
          self.data = Dataset::demo(self.period, self.revision);
        }
      }
      if ui.button("刷新示例数据").outline().clicked() {
        self.revision = self.revision.wrapping_add(1);
        self.data = Dataset::demo(self.period, self.revision);
      }
      ui.text(format_args!("样本版本 {:02}", self.revision + 1))
        .text_sm()
        .muted();
    });
  }
}

impl App for Dashboard {
  fn ui(&mut self, ui: &mut Ui<'_>) {
    self.header(ui);
    ui.scroll().fill().p(28).gap(22).children(|ui| {
      ui.column().w_fill().gap(8).children(|ui| {
        ui.text("数据总览").text_size(30).font_semibold();
        ui.text("从趋势到构成，让每一组数据都有清晰的表达。")
          .muted();
      });
      self.controls(ui);
      widgets::metrics(ui, &self.data);
      ui.flow().w_fill().gap(8).items_center().children(|ui| {
        for category in Category::ALL {
          let button = ui.button(category.label());
          let clicked = if self.category == category {
            button.primary().clicked()
          } else {
            button.outline().clicked()
          };
          if clicked {
            self.category = category;
          }
        }
        ui.text("悬停图表可查看数值").text_sm().muted();
      });
      ui.grid(460).gap(18).children(|ui| {
        for chart in ChartKind::ALL {
          if self.category == Category::All || chart.category() == self.category {
            chart.show(ui, &self.data);
          }
        }
      });
      widgets::channel_table(ui, &self.data, &mut self.sort);
      widgets::footer(ui);
    });
  }
}
