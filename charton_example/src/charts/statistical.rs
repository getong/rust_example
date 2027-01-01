use charton::prelude::*;

use super::{Entry, Example};
use crate::{Result, data};

pub fn register(examples: &mut Vec<Example>) {
  let entries: [Entry<LayeredChart>; 16] = [
    (
      "histogram",
      "直方图",
      "将连续测量值分箱，展示频数分布。",
      histogram,
    ),
    (
      "grouped_histogram",
      "分组直方图",
      "半透明叠加三个类别的分布。",
      grouped_histogram,
    ),
    (
      "normalized_histogram",
      "归一化直方图",
      "以相对频率替代原始计数。",
      normalized_histogram,
    ),
    (
      "density",
      "核密度估计",
      "用平滑密度曲线比较多个分布。",
      density,
    ),
    (
      "cumulative_density",
      "累积密度曲线",
      "核密度的累积积分，范围从零到一。",
      cumulative_density,
    ),
    (
      "ecdf",
      "经验累积分布",
      "窗口变换计算 CumeDist，使用阶梯插值绘制。",
      ecdf,
    ),
    (
      "boxplot",
      "箱线图",
      "比较各类别的中位数、四分位距和离群点。",
      boxplot,
    ),
    (
      "grouped_boxplot",
      "分组箱线图",
      "在类别内比较对照组和试验组。",
      grouped_boxplot,
    ),
    (
      "violin",
      "小提琴图",
      "镜像核密度曲线展示每个类别的分布形状。",
      violin,
    ),
    (
      "grouped_violin",
      "分组小提琴图",
      "在每个类别内部并排比较两组密度。",
      grouped_violin,
    ),
    (
      "violin_box",
      "小提琴与箱体",
      "密度轮廓叠加分位数箱体和中位数。",
      violin_box,
    ),
    (
      "raincloud",
      "雨云图",
      "叠加小提琴、分位数箱体和抖动原始点。",
      raincloud,
    ),
    (
      "jitter",
      "抖动散点图",
      "在分类轴上抖动位置，减少点的重叠。",
      jitter,
    ),
    (
      "beeswarm",
      "蜂群图",
      "通过蜂群排列减少重叠，保留个体观测。",
      beeswarm,
    ),
    (
      "quasirandom",
      "准随机散点图",
      "按密度展开点，形成类似小提琴的轮廓。",
      quasirandom,
    ),
    ("rug", "地毯图", "以短刻线标记每个原始样本的位置。", rug),
  ];
  examples.extend(
    entries
      .into_iter()
      .map(|(id, title, description, builder)| {
        Example::plot(
          id,
          title,
          "统计分布",
          description,
          "src/charts/statistical.rs",
          builder,
        )
      }),
  );
}

pub(super) fn histogram() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_hist()?
      .encode((alt::x("value").with_bins(24), alt::y("count")))?
      .with_title("Measurement distribution / 24 bins")
      .with_x_label("Measurement")
      .with_y_label("Count"),
  )
}

fn grouped_histogram() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_hist()?
      .configure_hist(|mark| mark.with_opacity(0.5))
      .encode((
        alt::x("value").with_bins(20),
        alt::y("count"),
        alt::color("segment"),
      ))?
      .with_title("Distributions by category"),
  )
}

fn normalized_histogram() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_hist()?
      .configure_hist(|mark| mark.with_opacity(0.5))
      .encode((
        alt::x("value").with_bins(20),
        alt::y("count").with_normalize(true),
        alt::color("segment"),
      ))?
      .with_title("Relative frequency by category")
      .with_y_label("Relative frequency"),
  )
}

fn density() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_density()?
      .configure_density(|mark| mark.with_opacity(0.4))
      .encode((alt::x("value"), alt::color("segment")))?
      .with_title("Kernel density estimates")
      .with_y_label("Density"),
  )
}

fn cumulative_density() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_density()?
      .configure_density(|mark| mark.with_cumulative(true).with_opacity(0.2))
      .encode((alt::x("value"), alt::color("segment")))?
      .with_title("Smoothed cumulative distribution")
      .with_y_label("Cumulative probability"),
  )
}

fn ecdf() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .transform_window(
        WindowTransform::new(WindowFieldDef::new("value", WindowOnlyOp::CumeDist, "ecdf"))
          .with_groupbys(["segment"]),
      )?
      .mark_line()?
      .configure_line(|mark| mark.with_interpolation("step"))
      .encode((alt::x("value"), alt::y("ecdf"), alt::color("segment")))?
      .with_title("Empirical cumulative distribution")
      .with_y_label("Cumulative probability"),
  )
}

fn boxplot() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_boxplot()?
      .encode((alt::x("segment"), alt::y("value"), alt::color("segment")))?
      .with_title("Measurement quartiles")
      .with_show_legend(false),
  )
}

fn grouped_boxplot() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_boxplot()?
      .encode((alt::x("segment"), alt::y("value"), alt::color("cohort")))?
      .with_title("Control versus trial / boxplots"),
  )
}

fn violin() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_violin()?
      .configure_violin(|mark| mark.with_opacity(0.65))
      .encode((alt::x("segment"), alt::y("value")))?
      .with_title("Measurement density / violins")
      .with_show_legend(false),
  )
}

fn grouped_violin() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_violin()?
      .configure_violin(|mark| mark.with_opacity(0.65))
      .encode((alt::x("segment"), alt::y("value"), alt::color("cohort")))?
      .with_title("Control versus trial / violins"),
  )
}

fn violin_box() -> Result<LayeredChart> {
  let samples = data::observations()?;
  let outline = chart!(&samples)?
    .mark_violin()?
    .configure_violin(|mark| {
      mark
        .with_color("#bfdbfe")
        .with_stroke("#2563eb")
        .with_opacity(0.8)
    })
    .encode((alt::x("segment"), alt::y("value")))?;
  let inner = chart!(&samples)?
    .transform_quantile_box(QuantileBoxTransform::new("value").with_category("segment"))?
    .mark_polygon()?
    .configure_polygon(|mark| mark.with_fill("white").with_stroke("#334155"))
    .encode((
      alt::x("x").with_category_labels("segment"),
      alt::y("y"),
      alt::path_group("path_group"),
    ))?;
  Ok(
    outline
      .and(inner)
      .with_title("Density with inner quartile box"),
  )
}

fn raincloud() -> Result<LayeredChart> {
  let rain = chart!(data::observations()?)?
    .mark_point()?
    .configure_point(|mark| {
      mark
        .with_layout("jitter")
        .with_size(2.0)
        .with_opacity(0.35)
        .with_dodge(false)
    })
    .encode((alt::x("segment"), alt::y("value"), alt::color("cohort")))?;
  Ok(
    violin_box()?
      .and(rain)
      .with_title("Raincloud / density, quartiles, observations"),
  )
}

fn point_layout(layout: &str, title: &str) -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_point()?
      .configure_point(|mark| mark.with_layout(layout).with_size(3.0).with_opacity(0.65))
      .encode((alt::x("segment"), alt::y("value"), alt::color("cohort")))?
      .with_title(title),
  )
}

fn jitter() -> Result<LayeredChart> {
  point_layout("jitter", "Individual measurements / jitter")
}

fn beeswarm() -> Result<LayeredChart> {
  point_layout("beeswarm", "Individual measurements / beeswarm")
}

fn quasirandom() -> Result<LayeredChart> {
  point_layout("quasirandom", "Individual measurements / quasirandom")
}

fn rug() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_tick()?
      .encode((alt::x("value"), alt::y("segment"), alt::color("segment")))?
      .with_title("Raw measurements / rug plot")
      .with_show_legend(false),
  )
}
