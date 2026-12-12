mod bar;
mod common;
mod heatmap;
mod line;
mod pie;
mod radar;
mod ratio;
mod scatter;

use cpui::{Sizing, Ui};

use crate::data::Dataset;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Category {
  #[default]
  All,
  Trend,
  Share,
  Comparison,
}

impl Category {
  pub(crate) const ALL: [Self; 4] = [Self::All, Self::Trend, Self::Share, Self::Comparison];

  pub(crate) fn label(self) -> &'static str {
    match self {
      Self::All => "全部图表",
      Self::Trend => "趋势分析",
      Self::Share => "构成占比",
      Self::Comparison => "对比分析",
    }
  }
}

#[derive(Clone, Copy, Debug, Hash)]
pub(crate) enum ChartKind {
  Line,
  Bar,
  Pie,
  Donut,
  Ratio,
  Radar,
  Scatter,
  Heatmap,
}

impl ChartKind {
  pub(crate) const ALL: [Self; 8] = [
    Self::Line,
    Self::Bar,
    Self::Pie,
    Self::Donut,
    Self::Ratio,
    Self::Radar,
    Self::Scatter,
    Self::Heatmap,
  ];

  pub(crate) fn category(self) -> Category {
    match self {
      Self::Line | Self::Heatmap => Category::Trend,
      Self::Pie | Self::Donut => Category::Share,
      Self::Bar | Self::Ratio | Self::Radar | Self::Scatter => Category::Comparison,
    }
  }

  fn title(self) -> &'static str {
    match self {
      Self::Line => "营收趋势",
      Self::Bar => "营收对比",
      Self::Pie => "渠道收入构成",
      Self::Donut => "访问设备分布",
      Self::Ratio => "渠道目标达成",
      Self::Radar => "运营能力画像",
      Self::Scatter => "广告投入与回报",
      Self::Heatmap => "用户活跃时段",
    }
  }

  fn subtitle(self) -> &'static str {
    match self {
      Self::Line => "折线面积图 · 观察本期与上期的营收变化",
      Self::Bar => "分组柱状图 · 对比各采样区间的营收表现",
      Self::Pie => "饼图 · 各渠道对总营收的贡献比例",
      Self::Donut => "环形图 · 不同设备的访问份额",
      Self::Ratio => "比例图 · 实际营收 / 渠道目标",
      Self::Radar => "雷达图 · 六个维度的标准化评分",
      Self::Scatter => "散点图 · 24 个广告计划的投入产出关系",
      Self::Heatmap => "热力图 · 按星期与 2 小时时段聚合的相对活跃度",
    }
  }

  pub(crate) fn show(self, ui: &mut Ui<'_>, data: &Dataset) {
    ui.key(self, |ui| {
      ui.card().w_fill().p(22).gap(10).rounded(14).children(|ui| {
        ui.row().w_fill().items_center().children(|ui| {
          ui.heading(self.title()).text_size(17);
          ui.spacer();
          ui.badge(self.category().label());
        });
        ui.text(self.subtitle()).text_sm().muted();
        let pointer = ui.pointer();
        ui.canvas(Sizing::FILL, 266).paint(|painter| {
          let (width, height) = painter.size();
          if width < 100.0 || height < 100.0 {
            return;
          }
          let response = painter.response();
          let bounds = response.rect();
          let pointer = pointer
            .filter(|_| response.hovered())
            .map(|(horizontal, vertical)| (horizontal - bounds.x, vertical - bounds.y));
          match self {
            Self::Line => line::draw(painter, data, pointer),
            Self::Bar => bar::draw(painter, data, pointer),
            Self::Pie => pie::draw(painter, &data.shares(), false, pointer),
            Self::Donut => pie::draw(painter, &data.devices, true, pointer),
            Self::Ratio => ratio::draw(painter, data, pointer),
            Self::Radar => radar::draw(painter, data, pointer),
            Self::Scatter => scatter::draw(painter, data, pointer),
            Self::Heatmap => heatmap::draw(painter, data, pointer),
          }
        });
      });
    });
  }
}
