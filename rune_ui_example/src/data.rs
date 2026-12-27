use std::cmp::Ordering;

pub(crate) const CHANNELS: [&str; 5] = ["自然搜索", "直接访问", "社交媒体", "付费推广", "其他渠道"];
const CAMPAIGNS: [&str; 12] = [
  "品牌关键词",
  "产品发现页",
  "年末精选",
  "会员专享",
  "内容推荐",
  "新品发布",
  "冬日好物",
  "老客回访",
  "精选专题",
  "限时优惠",
  "口碑推荐",
  "周末企划",
];
const OWNERS: [&str; 6] = ["林晓", "陈默", "周宁", "苏悦", "许言", "沈一"];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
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

  fn days(self) -> u64 {
    match self {
      Self::Week => 7,
      Self::Month => 30,
      Self::Quarter => 90,
    }
  }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Status {
  Active,
  Review,
  Paused,
}

impl Status {
  pub(crate) fn label(self) -> &'static str {
    match self {
      Self::Active => "投放中",
      Self::Review => "待优化",
      Self::Paused => "已暂停",
    }
  }
}

pub(crate) struct Record {
  pub(crate) id: String,
  pub(crate) name: String,
  pub(crate) channel: usize,
  pub(crate) owner: &'static str,
  pub(crate) visits: u64,
  pub(crate) orders: u64,
  pub(crate) revenue_cents: u64,
  pub(crate) previous_cents: u64,
  pub(crate) target_cents: u64,
  pub(crate) status: Status,
}

impl Record {
  pub(crate) fn conversion(&self) -> f64 {
    self.orders as f64 / self.visits.max(1) as f64 * 100.0
  }

  pub(crate) fn progress(&self) -> f64 {
    self.revenue_cents as f64 / self.target_cents.max(1) as f64
  }

  pub(crate) fn compare(&self, other: &Self, column: &str) -> Ordering {
    let order = match column {
      "name" => self.name.cmp(&other.name),
      "channel" => self.channel.cmp(&other.channel),
      "owner" => self.owner.cmp(other.owner),
      "visits" => self.visits.cmp(&other.visits),
      "orders" => self.orders.cmp(&other.orders),
      "conversion" => self.conversion().total_cmp(&other.conversion()),
      "target" => self.progress().total_cmp(&other.progress()),
      "status" => self.status.cmp(&other.status),
      _ => self.revenue_cents.cmp(&other.revenue_cents),
    };
    order.then_with(|| self.id.cmp(&other.id))
  }
}

pub(crate) fn demo(period: Period, revision: u32) -> Vec<Record> {
  (0 .. 60)
    .map(|index| {
      let channel = index % CHANNELS.len();
      let variation = (index as u64 * 113 + u64::from(revision) * 71) % 193;
      let visits = (60 + variation + (5 - channel) as u64 * 28) * period.days() / 7;
      let orders = visits * (24 + (index as u64 * 7 + variation) % 45) / 1000;
      let revenue_cents = orders * (9_800 + variation * 43);
      let previous_cents = revenue_cents * (76 + index as u64 % 19) / 100;
      let target_cents = revenue_cents * (85 + index as u64 * 7 % 80) / 100;
      Record {
        id: format!("GS-{:04}", index + 1),
        name: format!(
          "{} · {:02}",
          CAMPAIGNS[index % CAMPAIGNS.len()],
          index / 12 + 1
        ),
        channel,
        owner: OWNERS[index % OWNERS.len()],
        visits,
        orders,
        revenue_cents,
        previous_cents,
        target_cents,
        status: match index % 9 {
          3 | 7 => Status::Review,
          8 => Status::Paused,
          _ => Status::Active,
        },
      }
    })
    .collect()
}

#[derive(Default)]
pub(crate) struct Totals {
  pub(crate) revenue_cents: u64,
  pub(crate) previous_cents: u64,
  pub(crate) visits: u64,
  pub(crate) orders: u64,
}

impl Totals {
  pub(crate) fn from_rows<'a>(rows: impl Iterator<Item = &'a Record>) -> Self {
    rows.fold(Self::default(), |mut total, record| {
      total.revenue_cents += record.revenue_cents;
      total.previous_cents += record.previous_cents;
      total.visits += record.visits;
      total.orders += record.orders;
      total
    })
  }

  pub(crate) fn conversion(&self) -> f64 {
    self.orders as f64 / self.visits.max(1) as f64 * 100.0
  }

  pub(crate) fn growth(&self) -> f64 {
    if self.previous_cents == 0 {
      0.0
    } else {
      (self.revenue_cents as f64 / self.previous_cents as f64 - 1.0) * 100.0
    }
  }
}

pub(crate) fn number(value: u64) -> String {
  let digits = value.to_string();
  let mut result = String::with_capacity(digits.len() + digits.len() / 3);
  for (index, digit) in digits.chars().enumerate() {
    if index > 0 && (digits.len() - index).is_multiple_of(3) {
      result.push(',');
    }
    result.push(digit);
  }
  result
}

pub(crate) fn money(cents: u64) -> String {
  format!("¥ {}.{:02}", number(cents / 100), cents % 100)
}
