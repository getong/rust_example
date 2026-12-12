use cpui::Painter;

use super::common::{self, Plot};
use crate::{data::Dataset, theme::COLORS};

pub(super) fn draw(painter: &mut Painter<'_>, data: &Dataset, pointer: Option<(f32, f32)>) {
  let plot = Plot::new(painter);
  let horizontal_maximum = common::nice_max(data.campaigns.iter().map(|campaign| campaign.spend));
  let vertical_maximum = common::nice_max(data.campaigns.iter().map(|campaign| campaign.revenue));
  common::grid(painter, plot, vertical_maximum, "回报 / 万元");
  for step in 0 ..= 4 {
    let fraction = step as f64 / 4.0;
    common::label(
      painter,
      (plot.x(fraction) - 7.0, plot.bottom() + 10.0),
      format_args!("{:.0}", horizontal_maximum * fraction),
    );
  }
  common::label(
    painter,
    (plot.x(1.0) - 66.0, plot.bottom() + 27.0),
    "投入 / 万元",
  );
  let mut hovered = None;
  for (index, campaign) in data.campaigns.iter().enumerate() {
    let position = (
      plot.x(campaign.spend / horizontal_maximum),
      plot.y(campaign.revenue / vertical_maximum),
    );
    let active =
      pointer.is_some_and(|point| (point.0 - position.0).hypot(point.1 - position.1) < 11.0);
    let color = COLORS[campaign.channel];
    common::dot(
      painter,
      position,
      if active { 8.0 } else { 5.5 },
      color.alpha(0.72),
    );
    painter.circle(
      position,
      if active { 10.0 } else { 7.0 },
      1.0,
      color.alpha(0.35),
    );
    if active {
      hovered = Some((index, campaign));
    }
  }
  common::legend(
    painter,
    &[
      ("搜索广告", COLORS[0]),
      ("社交广告", COLORS[1]),
      ("内容投放", COLORS[2]),
    ],
  );
  if let (Some((index, campaign)), Some(point)) = (hovered, pointer) {
    common::tooltip(
      painter,
      point,
      &format!(
        "计划 {:02} · 投入 {:.1} / 回报 {:.1} 万元",
        index + 1,
        campaign.spend,
        campaign.revenue
      ),
    );
  }
}
