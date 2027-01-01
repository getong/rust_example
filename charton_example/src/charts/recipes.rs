use charton::prelude::*;

use super::{Entry, Example};
use crate::{Result, data};

pub fn register(examples: &mut Vec<Example>) {
  let entries: [Entry<LayeredChart>; 10] = [
    (
      "errorbar",
      "误差棒图",
      "由原始样本计算均值和标准差。",
      errorbar,
    ),
    (
      "bar_errorbar",
      "柱状图与误差棒",
      "分类均值柱叠加标准差误差棒。",
      bar_errorbar,
    ),
    (
      "waterfall",
      "瀑布图",
      "累计求和及计算变换生成浮动柱的起止位置。",
      waterfall,
    ),
    (
      "candlestick",
      "蜡烛图",
      "高低价线与开收盘浮动柱组合，使用合成价格。",
      candlestick,
    ),
    (
      "dumbbell",
      "哑铃图",
      "线段连接两个时期，端点颜色区分时期。",
      dumbbell,
    ),
    (
      "slope",
      "坡度图",
      "用两点之间的斜率比较不同产品的变化。",
      slope,
    ),
    (
      "bump",
      "排名变化图",
      "窗口排名变换，反转纵轴使第一名位于顶部。",
      bump,
    ),
    (
      "ribbon",
      "不确定性带",
      "多边形带叠加中心曲线，带宽为合成示意值。",
      ribbon,
    ),
    (
      "rolling_mean",
      "移动平均线",
      "原始序列与五点尾随移动平均叠加。",
      rolling_mean,
    ),
    (
      "regression",
      "线性回归拟合",
      "最小二乘直线叠加原始散点。",
      regression,
    ),
  ];
  examples.extend(
    entries
      .into_iter()
      .map(|(id, title, description, builder)| {
        Example::plot(
          id,
          title,
          "图层与变换",
          description,
          "src/charts/recipes.rs",
          builder,
        )
      }),
  );
}

fn errorbar() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_errorbar()?
      .encode((alt::x("segment"), alt::y("value"), alt::color("cohort")))?
      .with_title("Mean and standard deviation"),
  )
}

fn bar_errorbar() -> Result<LayeredChart> {
  let samples = data::observations()?;
  let bars = chart!(&samples)?
    .mark_bar()?
    .configure_bar(|mark| mark.with_opacity(0.65))
    .encode((
      alt::x("segment"),
      alt::y("value").with_aggregate("mean"),
      alt::color("cohort"),
    ))?;
  let errors = chart!(&samples)?.mark_errorbar()?.encode((
    alt::x("segment"),
    alt::y("value"),
    alt::color("cohort"),
  ))?;
  Ok(
    bars
      .and(errors)
      .with_title("Mean bars with standard deviation"),
  )
}

fn waterfall() -> Result<LayeredChart> {
  let step = [
    "Opening", "Cloud", "Database", "Costs", "Support", "Closing",
  ];
  let delta = [180.0, 64.0, 42.0, -53.0, -18.0, 0.0];
  let kind = [
    "Total", "Increase", "Increase", "Decrease", "Decrease", "Total",
  ];
  Ok(
    chart!(step, delta, kind)?
      .transform_window(WindowTransform::new(WindowFieldDef::new(
        "delta",
        WindowOnlyOp::CumulativeSum,
        "total",
      )))?
      .transform_calculate("base", |row| {
        if row.str("kind").as_deref() == Some("Total") {
          Some(0.0)
        } else {
          Some(row.val("total")? - row.val("delta")?)
        }
      })?
      .mark_bar()?
      .encode((
        alt::x("step"),
        alt::y("base"),
        alt::y2("total"),
        alt::color("kind"),
      ))?
      .with_title("Revenue bridge / waterfall")
      .with_y_label("Demo units"),
  )
}

fn candlestick() -> Result<LayeredChart> {
  let mut noise = data::Noise::new();
  let mut day = Vec::new();
  let mut open = Vec::new();
  let mut close = Vec::new();
  let mut low = Vec::new();
  let mut high = Vec::new();
  let mut direction = Vec::new();
  let mut previous = 100.0;
  for index in 1 ..= 22 {
    let opening = previous + noise.normal() * 0.5;
    let closing = opening + noise.normal() * 2.0;
    day.push(format!("D{index:02}"));
    open.push(opening);
    close.push(closing);
    high.push(opening.max(closing) + noise.uniform() * 2.0);
    low.push(opening.min(closing) - noise.uniform() * 2.0);
    direction.push(if closing >= opening { "Up" } else { "Down" });
    previous = closing;
  }
  let wicks = chart!(day, low, high, direction)?.mark_rule()?.encode((
    alt::x("day"),
    alt::y("low"),
    alt::y2("high"),
    alt::color("direction"),
  ))?;
  let bodies = chart!(day, open, close, direction)?
    .mark_bar()?
    .configure_bar(|mark| mark.with_width(0.65))
    .encode((
      alt::x("day"),
      alt::y("open"),
      alt::y2("close"),
      alt::color("direction"),
    ))?;
  Ok(
    wicks
      .and(bodies)
      .with_title("Synthetic OHLC prices / candlesticks")
      .configure_theme(|theme| theme.with_x_tick_label_angle(-45.0)),
  )
}

fn comparison() -> Result<Dataset> {
  Ok(
    Dataset::new()
      .with_column(
        "product",
        ["Cloud", "Database", "Analytics", "Security", "Support"],
      )?
      .with_column("before", [42.0, 68.0, 51.0, 37.0, 73.0])?
      .with_column("after", [71.0, 61.0, 83.0, 58.0, 65.0])?,
  )
}

fn comparison_long() -> Result<Dataset> {
  let products = ["Cloud", "Database", "Analytics", "Security", "Support"];
  let product: Vec<&str> = products.repeat(2);
  let period = [vec!["Before"; 5], vec!["After"; 5]].concat();
  let value = [42.0, 68.0, 51.0, 37.0, 73.0, 71.0, 61.0, 83.0, 58.0, 65.0];
  Ok(
    Dataset::new()
      .with_column("product", product)?
      .with_column("period", period)?
      .with_column("value", value)?,
  )
}

fn dumbbell() -> Result<LayeredChart> {
  let connectors = chart!(comparison()?)?
    .mark_rule()?
    .configure_rule(|mark| mark.with_color("#94a3b8").with_stroke_width(3.0))
    .encode((alt::x("product"), alt::y("before"), alt::y2("after")))?;
  let ends = chart!(comparison_long()?)?
    .mark_point()?
    .configure_point(|mark| mark.with_size(9.0).with_dodge(false))
    .encode((alt::x("product"), alt::y("value"), alt::color("period")))?;
  Ok(
    connectors
      .and(ends)
      .coord_flip()
      .with_title("Product score / before and after"),
  )
}

fn slope() -> Result<LayeredChart> {
  let samples = comparison_long()?;
  let lines = chart!(&samples)?.mark_line()?.encode((
    alt::x("period"),
    alt::y("value"),
    alt::color("product"),
  ))?;
  let points = chart!(&samples)?
    .mark_point()?
    .configure_point(|mark| mark.with_size(7.0).with_dodge(false))
    .encode((alt::x("period"), alt::y("value"), alt::color("product")))?;
  Ok(
    lines
      .and(points)
      .with_title("Product score change / slopes"),
  )
}

fn bump() -> Result<LayeredChart> {
  let mut quarter = Vec::new();
  let mut product = Vec::new();
  let mut score = Vec::new();
  for index in 1 ..= 6 {
    for (product_index, name) in ["Cloud", "Database", "Analytics", "Security"]
      .into_iter()
      .enumerate()
    {
      quarter.push(format!("Q{index}"));
      product.push(name);
      score.push(40.0 + (f64::from(index) * 0.9 + product_index as f64 * 1.6).sin() * 25.0);
    }
  }
  let samples = Dataset::new()
    .with_column("quarter", quarter)?
    .with_column("product", product)?
    .with_column("score", score)?;
  let ranks = || {
    WindowTransform::new(WindowFieldDef::new("score", WindowOnlyOp::Rank, "rank"))
      .with_groupbys(["quarter"])
  };
  let lines = chart!(&samples)?
    .transform_window(ranks())?
    .mark_line()?
    .configure_line(|mark| mark.with_stroke_width(3.0))
    .encode((
      alt::x("quarter"),
      alt::y("rank").with_reverse(true),
      alt::color("product"),
    ))?;
  let points = chart!(&samples)?
    .transform_window(ranks())?
    .mark_point()?
    .configure_point(|mark| mark.with_size(7.0).with_dodge(false))
    .encode((
      alt::x("quarter"),
      alt::y("rank").with_reverse(true),
      alt::color("product"),
    ))?;
  Ok(
    lines
      .and(points)
      .with_title("Quarterly product rank / lower score ranks first"),
  )
}

fn ribbon() -> Result<LayeredChart> {
  let month: Vec<f64> = (1 ..= 36).map(f64::from).collect();
  let mean: Vec<f64> = month
    .iter()
    .map(|time| 40.0 + time * 0.7 + (time * 0.3).sin() * 7.0)
    .collect();
  let horizontal: Vec<f64> = month.iter().chain(month.iter().rev()).copied().collect();
  let vertical: Vec<f64> = mean
    .iter()
    .enumerate()
    .map(|(index, value)| value - 4.0 - index as f64 * 0.12)
    .chain(
      mean
        .iter()
        .enumerate()
        .rev()
        .map(|(index, value)| value + 4.0 + index as f64 * 0.12),
    )
    .collect();
  let band = chart!(horizontal, vertical)?
    .mark_polygon()?
    .configure_polygon(|mark| mark.with_fill("#bfdbfe").with_stroke("none"))
    .encode((alt::x("horizontal"), alt::y("vertical")))?;
  let center = chart!(month, mean)?
    .mark_line()?
    .configure_line(|mark| mark.with_color("#2563eb").with_stroke_width(2.5))
    .encode((alt::x("month"), alt::y("mean")))?;
  Ok(
    band
      .and(center)
      .with_title("Trend with illustrative uncertainty band")
      .with_x_label("Month")
      .with_y_label("Measurement"),
  )
}

fn rolling_mean() -> Result<LayeredChart> {
  let month: Vec<f64> = (1 ..= 60).map(f64::from).collect();
  let mut noise = data::Noise::new();
  let raw: Vec<f64> = month
    .iter()
    .map(|time| 40.0 + time * 0.4 + (time * 0.25).sin() * 10.0 + noise.normal() * 4.0)
    .collect();
  let smoothed: Vec<f64> = (0 .. raw.len())
    .map(|index| {
      let start = index.saturating_sub(4);
      raw[start ..= index].iter().sum::<f64>() / (index - start + 1) as f64
    })
    .collect();
  let original = chart!(month, raw)?
    .mark_line()?
    .configure_line(|mark| mark.with_color("#94a3b8").with_opacity(0.7))
    .encode((alt::x("month"), alt::y("raw")))?;
  let average = chart!(month, smoothed)?
    .mark_line()?
    .configure_line(|mark| mark.with_color("#2563eb").with_stroke_width(3.0))
    .encode((alt::x("month"), alt::y("smoothed")))?;
  Ok(
    original
      .and(average)
      .with_title("Raw observations and trailing 5-point mean")
      .with_y_label("Measurement"),
  )
}

fn regression() -> Result<LayeredChart> {
  let samples = data::observations()?;
  let horizontal = samples.get_column::<f64>("feature")?;
  let vertical = samples.get_column::<f64>("value")?;
  let mean_horizontal = horizontal.iter().sum::<f64>() / horizontal.len() as f64;
  let mean_vertical = vertical.iter().sum::<f64>() / vertical.len() as f64;
  let slope = horizontal
    .iter()
    .zip(vertical)
    .map(|(input, output)| (input - mean_horizontal) * (output - mean_vertical))
    .sum::<f64>()
    / horizontal
      .iter()
      .map(|input| (input - mean_horizontal).powi(2))
      .sum::<f64>();
  let input = [
    horizontal.iter().copied().fold(f64::INFINITY, f64::min),
    horizontal.iter().copied().fold(f64::NEG_INFINITY, f64::max),
  ];
  let fitted = input.map(|value| mean_vertical + slope * (value - mean_horizontal));
  let dots = chart!(&samples)?
    .mark_point()?
    .configure_point(|mark| mark.with_size(3.5).with_opacity(0.4))
    .encode((alt::x("feature"), alt::y("value")))?;
  let fit = chart!(input, fitted)?
    .mark_line()?
    .configure_line(|mark| mark.with_color("#e11d48").with_stroke_width(3.0))
    .encode((alt::x("input"), alt::y("fitted")))?;
  Ok(
    dots
      .and(fit)
      .with_title("Least-squares linear fit")
      .with_x_label("Feature")
      .with_y_label("Measurement"),
  )
}
