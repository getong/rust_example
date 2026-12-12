use cpui::Color;

use crate::theme::COLORS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Period {
  Week,
  #[default]
  Month,
  Quarter,
}

impl Period {
  pub(crate) const ALL: [Self; 3] = [Self::Week, Self::Month, Self::Quarter];

  pub(crate) fn label(self) -> &'static str {
    match self {
      Self::Week => "近 7 天",
      Self::Month => "近 30 天",
      Self::Quarter => "近 90 天",
    }
  }

  fn days(self) -> usize {
    match self {
      Self::Week => 7,
      Self::Month => 30,
      Self::Quarter => 90,
    }
  }
}

pub(crate) struct Slice {
  pub(crate) label: &'static str,
  pub(crate) value: f64,
  pub(crate) color: Color,
}

pub(crate) struct Channel {
  pub(crate) label: &'static str,
  pub(crate) color: Color,
  pub(crate) visits: u32,
  pub(crate) orders: u32,
  pub(crate) revenue: f64,
  pub(crate) target: f64,
}

pub(crate) struct Campaign {
  pub(crate) spend: f64,
  pub(crate) revenue: f64,
  pub(crate) channel: usize,
}

pub(crate) struct Dataset {
  pub(crate) labels: Vec<String>,
  pub(crate) current: Vec<f64>,
  pub(crate) previous: Vec<f64>,
  pub(crate) channels: Vec<Channel>,
  pub(crate) devices: Vec<Slice>,
  pub(crate) radar: [f64; 6],
  pub(crate) radar_previous: [f64; 6],
  pub(crate) campaigns: Vec<Campaign>,
  pub(crate) activity: [[f64; 12]; 7],
}

impl Dataset {
  pub(crate) fn demo(period: Period, revision: u32) -> Self {
    let days = period.days();
    let count = match period {
      Period::Week => 7,
      Period::Month => 10,
      Period::Quarter => 12,
    };
    let seed = revision.wrapping_mul(97).wrapping_add(days as u32);
    let interval = days as f64 / count as f64;
    let current: Vec<f64> = (0 .. count)
      .map(|index| {
        let trend = 2.4 + index as f64 * 0.19;
        (trend + noise(seed, index) * 1.5) * interval
      })
      .collect();
    let previous = current
      .iter()
      .enumerate()
      .map(|(index, value)| value * (0.66 + noise(seed + 7, index) * 0.23))
      .collect();
    let revenue = current.iter().sum::<f64>() * 1000.0;
    let weights: Vec<f64> = [0.34, 0.25, 0.19, 0.14, 0.08]
      .into_iter()
      .enumerate()
      .map(|(index, value)| value * (0.8 + noise(seed + 11, index) * 0.4))
      .collect();
    let weight_sum: f64 = weights.iter().sum();
    let channels: Vec<Channel> = ["自然搜索", "直接访问", "社交媒体", "付费推广", "其他渠道"]
      .into_iter()
      .enumerate()
      .map(|(index, label)| {
        let channel_revenue = revenue * weights[index] / weight_sum;
        let orders = (channel_revenue / (160.0 + index as f64 * 32.0)).round() as u32;
        Channel {
          label,
          color: COLORS[index],
          visits: (orders as f64 / (0.034 + index as f64 * 0.006)).round() as u32,
          orders,
          revenue: channel_revenue,
          target: channel_revenue / (0.62 + noise(seed + 18, index) * 0.52),
        }
      })
      .collect();
    let visits: u32 = channels.iter().map(|channel| channel.visits).sum();
    let mobile_share = 0.56 + noise(seed + 25, 0) * 0.1;
    let desktop_share = 0.27 + noise(seed + 25, 1) * 0.04;
    let devices = [
      ("移动端", mobile_share),
      ("桌面端", desktop_share),
      ("平板端", 1.0 - mobile_share - desktop_share),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (label, share))| Slice {
      label,
      value: visits as f64 * share,
      color: COLORS[index],
    })
    .collect();
    Self {
      labels: (0 .. count)
        .map(|index| format!("D{}", ((index + 1) * days).div_ceil(count)))
        .collect(),
      current,
      previous,
      channels,
      devices,
      radar: std::array::from_fn(|index| 62.0 + noise(seed + 40, index) * 32.0),
      radar_previous: std::array::from_fn(|index| 44.0 + noise(seed + 41, index) * 32.0),
      campaigns: (0 .. 24)
        .map(|index| {
          let spend = 0.5 + noise(seed + 50, index) * 9.0;
          Campaign {
            spend,
            revenue: spend * (1.3 + noise(seed + 51, index) * 2.0),
            channel: index % 3,
          }
        })
        .collect(),
      activity: std::array::from_fn(|day| {
        std::array::from_fn(|hour| {
          let peak = if (4 .. 10).contains(&hour) { 0.4 } else { 0.02 };
          (peak + noise(seed + 60, day * 12 + hour) * 0.6).min(1.0)
        })
      }),
    }
  }

  pub(crate) fn revenue(&self) -> f64 {
    self.channels.iter().map(|channel| channel.revenue).sum()
  }

  pub(crate) fn visits(&self) -> u32 {
    self.channels.iter().map(|channel| channel.visits).sum()
  }

  pub(crate) fn orders(&self) -> u32 {
    self.channels.iter().map(|channel| channel.orders).sum()
  }

  pub(crate) fn growth(&self) -> f64 {
    self.current.iter().sum::<f64>() / self.previous.iter().sum::<f64>() - 1.0
  }

  pub(crate) fn shares(&self) -> Vec<Slice> {
    self
      .channels
      .iter()
      .map(|channel| Slice {
        label: channel.label,
        value: channel.revenue,
        color: channel.color,
      })
      .collect()
  }
}

fn noise(seed: u32, index: usize) -> f64 {
  let mut value = seed.wrapping_add((index as u32).wrapping_mul(374_761_393));
  value = (value ^ (value >> 13)).wrapping_mul(1_274_126_177);
  f64::from(value ^ (value >> 16)) / f64::from(u32::MAX)
}
