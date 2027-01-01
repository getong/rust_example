use charton::prelude::*;

use super::{Entry, Example};
use crate::{Result, data};

pub fn register(examples: &mut Vec<Example>) {
  let entries: [Entry<LayeredChart>; 13] = [
    ("pie", "饼图", "将堆叠柱在极坐标中转换为扇区。", pie),
    ("donut", "环形图", "设置内半径，为饼图增加中心留白。", donut),
    ("rose", "玫瑰图", "分类映射到角度，数值映射到半径。", rose),
    (
      "wind_rose",
      "堆叠风玫瑰图",
      "在八个方向内堆叠不同风速等级。",
      wind_rose,
    ),
    (
      "heatmap",
      "分类热力图",
      "以色彩编码一周各时段的活动强度。",
      heatmap,
    ),
    (
      "annotated_heatmap",
      "带数值热力图",
      "在矩形色块上叠加原始数值标签。",
      annotated_heatmap,
    ),
    (
      "density_2d",
      "二维核密度热力图",
      "将散点估计为二维连续概率密度。",
      density_2d,
    ),
    (
      "contour",
      "标量场等高线",
      "在规则网格上绘制 sin(x) cos(y) 的等值线。",
      contour,
    ),
    (
      "density_contour",
      "二维密度等高线",
      "二维核密度变换后提取等密度线。",
      density_contour,
    ),
    (
      "facet_wrap",
      "环绕分面图",
      "每个类别单独成面板，共享测量尺度。",
      facet_wrap,
    ),
    (
      "facet_grid",
      "二维网格分面",
      "按类别和队列两个维度组织散点面板。",
      facet_grid,
    ),
    (
      "log_scatter",
      "对数坐标散点图",
      "在对数尺度上展示跨数量级的关系。",
      log_scatter,
    ),
    (
      "spiral",
      "参数路径图",
      "使用保持顶点顺序的 path 标记绘制螺旋。",
      spiral,
    ),
  ];
  examples.extend(
    entries
      .into_iter()
      .map(|(id, title, description, builder)| {
        Example::plot(
          id,
          title,
          "科学与坐标",
          description,
          "src/charts/scientific.rs",
          builder,
        )
      }),
  );
}

fn pie() -> Result<LayeredChart> {
  let category = ["Cloud", "Database", "Analytics", "Security", "Support"];
  let value = [35.0, 25.0, 20.0, 12.0, 8.0];
  Ok(
    chart!(category, value)?
      .mark_bar()?
      .encode((alt::x(""), alt::y("value"), alt::color("category")))?
      .with_coord(CoordSystem::Polar)
      .with_title("Product revenue share"),
  )
}

fn donut() -> Result<LayeredChart> {
  Ok(
    pie()?
      .with_inner_radius(0.58)
      .with_title("Product revenue share / donut"),
  )
}

fn rose() -> Result<LayeredChart> {
  let direction = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
  let value = [12.0, 28.0, 19.0, 36.0, 17.0, 25.0, 41.0, 22.0];
  Ok(
    chart!(direction, value)?
      .mark_bar()?
      .encode((
        alt::x("direction"),
        alt::y("value"),
        alt::color("direction"),
      ))?
      .with_coord(CoordSystem::Polar)
      .with_title("Directional intensity / rose")
      .with_show_legend(false),
  )
}

fn wind_rose() -> Result<LayeredChart> {
  let mut direction = Vec::new();
  let mut speed = Vec::new();
  let mut frequency = Vec::new();
  for (direction_index, label) in ["N", "NE", "E", "SE", "S", "SW", "W", "NW"]
    .into_iter()
    .enumerate()
  {
    for (speed_index, band) in ["Light", "Moderate", "Strong"].into_iter().enumerate() {
      direction.push(label);
      speed.push(band);
      frequency.push((4 + (direction_index * 7 + speed_index * 11) % 18) as f64);
    }
  }
  Ok(
    chart!(direction, speed, frequency)?
      .mark_bar()?
      .encode((
        alt::x("direction"),
        alt::y("frequency").with_stack("stacked"),
        alt::color("speed"),
      ))?
      .with_coord(CoordSystem::Polar)
      .with_title("Wind frequency by speed band"),
  )
}

pub(super) fn heatmap() -> Result<LayeredChart> {
  Ok(
    chart!(data::heatmap()?)?
      .mark_rect()?
      .encode((alt::x("day"), alt::y("hour"), alt::color("value")))?
      .configure_theme(|theme| theme.with_color_map(ColorMap::GnBu))
      .with_title("Weekly activity intensity"),
  )
}

fn annotated_heatmap() -> Result<LayeredChart> {
  let cells = data::heatmap()?;
  let values = cells.get_column::<f64>("value")?;
  let labels = |light: bool| -> Result<LayeredChart> {
    let indices: Vec<usize> = values
      .iter()
      .enumerate()
      .filter_map(|(index, value)| ((*value >= 60.0) == light).then_some(index))
      .collect();
    let positions = cells
      .take_rows(&indices)?
      .select(&["day", "hour", "label"])?;
    Ok(
      chart!(positions)?
        .mark_text()?
        .configure_text(|mark| {
          mark
            .with_color(if light { "#ffffff" } else { "#0f172a" })
            .with_size(15.0)
        })
        .encode((alt::x("day"), alt::y("hour"), alt::text("label")))?
        .into(),
    )
  };
  Ok(
    heatmap()?
      .and(labels(false)?)
      .and(labels(true)?)
      .with_title("Weekly activity / annotated cells"),
  )
}

fn density_2d() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_density_2d()?
      .configure_density_2d(|mark| mark.with_grid_size(40).with_padding(0.2))
      .encode((alt::x("feature"), alt::y("value")))?
      .configure_theme(|theme| theme.with_color_map(ColorMap::Viridis))
      .with_title("Bivariate kernel density"),
  )
}

fn contour() -> Result<LayeredChart> {
  Ok(
    chart!(data::scalar_field()?)?
      .mark_contour("height")?
      .configure_contour(|mark| mark.with_levels(12).with_stroke_width(1.5))
      .encode((alt::x("horizontal"), alt::y("vertical")))?
      .configure_theme(|theme| theme.with_color_map(ColorMap::Viridis))
      .with_title("Contours of sin(x) cos(y)"),
  )
}

fn density_contour() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .transform_density_2d(
        Density2DTransform::new("feature", "value")
          .with_grid_size(40)
          .with_padding(0.3),
      )?
      .mark_contour("density")?
      .configure_contour(|mark| mark.with_levels(9).with_stroke_width(1.5))
      .encode((alt::x("x"), alt::y("y")))?
      .configure_theme(|theme| theme.with_color_map(ColorMap::Viridis))
      .with_title("Joint density / contour lines"),
  )
}

fn facet_wrap() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_point()?
      .configure_point(|mark| mark.with_size(3.0).with_opacity(0.7))
      .encode((alt::x("feature"), alt::y("value"), alt::color("cohort")))?
      .facet(FacetSpec::wrap("segment").with_columns(3))
      .with_title("One panel per category"),
  )
}

fn facet_grid() -> Result<LayeredChart> {
  Ok(
    chart!(data::observations()?)?
      .mark_point()?
      .configure_point(|mark| mark.with_size(3.0).with_opacity(0.7))
      .encode((alt::x("feature"), alt::y("value")))?
      .facet(FacetSpec::grid("cohort", "segment").with_strategy("fixed"))
      .with_title("Category by cohort / facet grid"),
  )
}

fn log_scatter() -> Result<LayeredChart> {
  let input: Vec<f64> = (0 .. 80)
    .map(|index| 10_f64.powf(f64::from(index) / 20.0))
    .collect();
  let output: Vec<f64> = input
    .iter()
    .enumerate()
    .map(|(index, value)| value.powf(0.7) * (1.3 + (index as f64 * 1.7).sin() * 0.25))
    .collect();
  Ok(
    chart!(input, output)?
      .mark_point()?
      .configure_point(|mark| mark.with_size(4.0).with_opacity(0.7))
      .encode((
        alt::x("input").with_scale(Scale::Log),
        alt::y("output").with_scale(Scale::Log),
      ))?
      .with_title("Power law / logarithmic axes"),
  )
}

fn spiral() -> Result<LayeredChart> {
  let horizontal: Vec<f64> = (0 .. 400)
    .map(|index| {
      let angle = f64::from(index) * 0.055;
      angle * angle.cos()
    })
    .collect();
  let vertical: Vec<f64> = (0 .. 400)
    .map(|index| {
      let angle = f64::from(index) * 0.055;
      angle * angle.sin()
    })
    .collect();
  Ok(
    chart!(horizontal, vertical)?
      .mark_path()?
      .encode((alt::x("horizontal"), alt::y("vertical")))?
      .with_title("Archimedean spiral / ordered path"),
  )
}
