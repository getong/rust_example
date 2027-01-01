use charton::prelude::*;

use super::{Entry, Example};
use crate::{Result, data};

pub fn register(examples: &mut Vec<Example>) {
  let entries: [Entry<LayeredChart>; 18] = [
    ("bar", "柱状图", "按产品汇总销售额，展示分类比较。", bar),
    (
      "horizontal_bar",
      "横向条形图",
      "翻转坐标轴，适合较长的分类名称。",
      horizontal_bar,
    ),
    (
      "grouped_bar",
      "分组柱状图",
      "区域映射为颜色，在产品分类内并排排列。",
      grouped_bar,
    ),
    (
      "stacked_bar",
      "堆叠柱状图",
      "使用堆叠位置比较各区域贡献与总量。",
      stacked_bar,
    ),
    (
      "normalized_bar",
      "百分比堆叠柱状图",
      "把每个产品的区域销售额归一化为占比。",
      normalized_bar,
    ),
    (
      "diverging_bar",
      "正负柱状图",
      "比较正负变化，零基线分隔增长和下降。",
      diverging_bar,
    ),
    (
      "lollipop",
      "棒棒糖图",
      "线段与端点叠加，用较少墨水表达数值。",
      lollipop,
    ),
    ("line", "折线图", "展示 36 个月的连续变化趋势。", line),
    (
      "multi_line",
      "多序列折线图",
      "颜色分组连接三条业务时间序列。",
      multi_line,
    ),
    (
      "step_line",
      "阶梯折线图",
      "使用 step 插值表现离散时点的状态变化。",
      step_line,
    ),
    (
      "smooth_line",
      "LOESS 平滑曲线",
      "局部回归平滑原始观测趋势。",
      smooth_line,
    ),
    ("scatter", "散点图", "展示两个连续变量的相关关系。", scatter),
    (
      "bubble",
      "气泡图",
      "点大小编码第三个变量，颜色区分类别。",
      bubble,
    ),
    (
      "shape_scatter",
      "多形状散点图",
      "颜色和形状共同编码分组。",
      shape_scatter,
    ),
    ("area", "面积图", "填充曲线下方区域，突出总量的变化。", area),
    (
      "stacked_area",
      "堆叠面积图",
      "展示三个业务的累计规模和组成变化。",
      stacked_area,
    ),
    (
      "normalized_area",
      "百分比堆叠面积图",
      "展示各业务随时间变化的贡献比例。",
      normalized_area,
    ),
    (
      "streamgraph",
      "河流图",
      "中心堆叠面积，突出不同序列的起伏。",
      streamgraph,
    ),
  ];
  examples.extend(
    entries
      .into_iter()
      .map(|(id, title, description, builder)| {
        Example::plot(
          id,
          title,
          "基础图表",
          description,
          "src/charts/basic.rs",
          builder,
        )
      }),
  );
}

pub(super) fn bar() -> Result<LayeredChart> {
  Ok(
    chart!(data::sales()?)?
      .mark_bar()?
      .encode((
        alt::x("product"),
        alt::y("revenue").with_aggregate("sum"),
        alt::color("product"),
      ))?
      .with_title("Revenue by product")
      .with_y_label("Revenue (demo units)")
      .with_show_legend(false),
  )
}

fn horizontal_bar() -> Result<LayeredChart> {
  Ok(
    bar()?
      .coord_flip()
      .with_title("Product revenue / horizontal"),
  )
}

fn grouped_bar() -> Result<LayeredChart> {
  Ok(
    chart!(data::sales()?)?
      .mark_bar()?
      .encode((alt::x("product"), alt::y("revenue"), alt::color("region")))?
      .with_title("Revenue by product and region"),
  )
}

fn stacked_bar() -> Result<LayeredChart> {
  Ok(
    chart!(data::sales()?)?
      .mark_bar()?
      .encode((
        alt::x("product"),
        alt::y("revenue").with_stack("stacked"),
        alt::color("region"),
      ))?
      .with_title("Regional contribution / stacked"),
  )
}

fn normalized_bar() -> Result<LayeredChart> {
  Ok(
    chart!(data::sales()?)?
      .mark_bar()?
      .encode((
        alt::x("product"),
        alt::y("revenue").with_stack("normalize"),
        alt::color("region"),
      ))?
      .with_title("Regional revenue share")
      .with_y_label("Share"),
  )
}

fn diverging_bar() -> Result<LayeredChart> {
  let product = ["Cloud", "Database", "Analytics", "Security", "Support"];
  let change = [32.0, -18.0, 24.0, -9.0, 15.0];
  let direction = ["Growth", "Decline", "Growth", "Decline", "Growth"];
  Ok(
    chart!(product, change, direction)?
      .mark_bar()?
      .encode((alt::x("product"), alt::y("change"), alt::color("direction")))?
      .with_title("Quarterly revenue change"),
  )
}

fn lollipop() -> Result<LayeredChart> {
  let product = ["Cloud", "Database", "Analytics", "Security", "Support"];
  let revenue = [84.0, 67.0, 92.0, 56.0, 43.0];
  let baseline = [0.0; 5];
  let stems = chart!(product, revenue, baseline)?
    .mark_rule()?
    .configure_rule(|mark| mark.with_color("#94a3b8").with_stroke_width(3.0))
    .encode((alt::x("product"), alt::y("baseline"), alt::y2("revenue")))?;
  let dots = chart!(product, revenue)?
    .mark_point()?
    .configure_point(|mark| mark.with_size(11.0))
    .encode((alt::x("product"), alt::y("revenue")))?;
  Ok(
    stems
      .and(dots)
      .coord_flip()
      .with_title("Revenue / lollipop"),
  )
}

pub(super) fn line() -> Result<LayeredChart> {
  let month: Vec<f64> = (1 ..= 36).map(f64::from).collect();
  let value: Vec<f64> = month
    .iter()
    .map(|time| 40.0 + time * 0.8 + (time * 0.4).sin() * 9.0)
    .collect();
  Ok(
    chart!(month, value)?
      .mark_line()?
      .encode((alt::x("month"), alt::y("value")))?
      .with_title("Monthly active customers")
      .with_x_label("Month"),
  )
}

pub(super) fn multi_line() -> Result<LayeredChart> {
  Ok(
    chart!(data::series()?)?
      .mark_line()?
      .encode((alt::x("month"), alt::y("value"), alt::color("group")))?
      .with_title("Three product trajectories")
      .with_x_label("Month"),
  )
}

fn step_line() -> Result<LayeredChart> {
  Ok(
    chart!(data::series()?)?
      .mark_line()?
      .configure_line(|mark| mark.with_interpolation("step"))
      .encode((alt::x("month"), alt::y("value"), alt::color("group")))?
      .with_title("Step interpolation"),
  )
}

fn smooth_line() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_line()?
      .configure_line(|mark| mark.with_loess(true).with_loess_bandwidth(0.5))
      .encode((alt::x("feature"), alt::y("value"), alt::color("segment")))?
      .with_title("LOESS smoothed observations"),
  )
}

pub(super) fn scatter() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_point()?
      .configure_point(|mark| mark.with_size(4.0).with_opacity(0.65))
      .encode((alt::x("feature"), alt::y("value"), alt::color("segment")))?
      .with_title("Feature versus measurement"),
  )
}

fn bubble() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_point()?
      .configure_point(|mark| mark.with_opacity(0.45))
      .encode((
        alt::x("feature"),
        alt::y("value"),
        alt::size("weight"),
        alt::color("segment"),
      ))?
      .with_title("Bubble size encodes weight"),
  )
}

fn shape_scatter() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_point()?
      .configure_point(|mark| mark.with_size(5.0).with_opacity(0.7))
      .encode((
        alt::x("feature"),
        alt::y("value"),
        alt::color("segment"),
        alt::shape("segment"),
      ))?
      .with_title("Colour and shape encode category"),
  )
}

fn area() -> Result<LayeredChart> {
  let month: Vec<f64> = (1 ..= 36).map(f64::from).collect();
  let value: Vec<f64> = month
    .iter()
    .map(|time| 40.0 + time * 0.8 + (time * 0.4).sin() * 9.0)
    .collect();
  Ok(
    chart!(month, value)?
      .mark_area()?
      .configure_area(|mark| mark.with_opacity(0.65))
      .encode((alt::x("month"), alt::y("value")))?
      .with_title("Customer growth / area"),
  )
}

fn area_stack(position: &str, title: &str) -> Result<LayeredChart> {
  Ok(
    chart!(data::series()?)?
      .mark_area()?
      .configure_area(|mark| mark.with_opacity(0.85))
      .encode((
        alt::x("month"),
        alt::y("value").with_stack(position),
        alt::color("group"),
      ))?
      .with_title(title),
  )
}

fn stacked_area() -> Result<LayeredChart> {
  area_stack("stacked", "Product volume / stacked area")
}

fn normalized_area() -> Result<LayeredChart> {
  area_stack("normalize", "Product share over time")
}

fn streamgraph() -> Result<LayeredChart> {
  area_stack("center", "Product volume / streamgraph")
}
