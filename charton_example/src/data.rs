use charton::prelude::*;

use crate::Result;

pub fn sales() -> Result<Dataset> {
  let mut product = Vec::new();
  let mut region = Vec::new();
  let mut revenue = Vec::new();
  for (product_index, name) in ["Cloud", "Database", "Analytics", "Security", "Support"]
    .into_iter()
    .enumerate()
  {
    for (region_index, place) in ["East", "West", "North"].into_iter().enumerate() {
      product.push(name);
      region.push(place);
      revenue.push(28.0 + ((product_index * 31 + region_index * 23 + 17) % 71) as f64);
    }
  }
  Ok(
    Dataset::new()
      .with_column("product", product)?
      .with_column("region", region)?
      .with_column("revenue", revenue)?,
  )
}

pub fn series() -> Result<Dataset> {
  let mut month = Vec::new();
  let mut value = Vec::new();
  let mut group = Vec::new();
  for (group_index, name) in ["Cloud", "Database", "Analytics"].into_iter().enumerate() {
    for index in 0 .. 36 {
      let time = f64::from(index);
      month.push(time + 1.0);
      value.push(
        28.0
          + group_index as f64 * 17.0
          + time * (0.55 + group_index as f64 * 0.2)
          + (time * 0.38 + group_index as f64 * 1.7).sin() * 11.0,
      );
      group.push(name);
    }
  }
  Ok(
    Dataset::new()
      .with_column("month", month)?
      .with_column("value", value)?
      .with_column("group", group)?,
  )
}

pub fn observations() -> Result<Dataset> {
  let mut category = Vec::new();
  let mut cohort = Vec::new();
  let mut value = Vec::new();
  let mut feature = Vec::new();
  let mut weight = Vec::new();
  let mut noise = Noise::new();
  for (group_index, name) in ["Alpha", "Beta", "Gamma"].into_iter().enumerate() {
    for index in 0 .. 100 {
      let normal = noise.normal();
      let measurement = 45.0 + group_index as f64 * 16.0 + normal * 8.0;
      category.push(name);
      cohort.push(if index % 2 == 0 { "Control" } else { "Trial" });
      value.push(measurement + if index % 2 == 0 { 0.0 } else { 5.0 });
      feature.push(8.0 + group_index as f64 * 2.0 + normal * 0.9 + noise.normal());
      weight.push(3.0 + noise.uniform() * 12.0);
    }
  }
  Ok(
    Dataset::new()
      .with_column("segment", category)?
      .with_column("cohort", cohort)?
      .with_column("value", value)?
      .with_column("feature", feature)?
      .with_column("weight", weight)?,
  )
}

pub fn heatmap() -> Result<Dataset> {
  let mut day = Vec::new();
  let mut hour = Vec::new();
  let mut value = Vec::new();
  let mut label = Vec::new();
  for (day_index, name) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    .into_iter()
    .enumerate()
  {
    for (hour_index, time) in ["08:00", "10:00", "12:00", "14:00", "16:00", "18:00"]
      .into_iter()
      .enumerate()
    {
      let count = 15 + (day_index * 17 + hour_index * 29) % 85;
      day.push(name);
      hour.push(time);
      value.push(count as f64);
      label.push(count.to_string());
    }
  }
  Ok(
    Dataset::new()
      .with_column("day", day)?
      .with_column("hour", hour)?
      .with_column("value", value)?
      .with_column("label", label)?,
  )
}

pub fn scalar_field() -> Result<Dataset> {
  let mut horizontal = Vec::new();
  let mut vertical = Vec::new();
  let mut height = Vec::new();
  for column in 0 .. 41 {
    for row in 0 .. 41 {
      let horizontal_value = -3.0 + f64::from(column) * 0.15;
      let vertical_value = -3.0 + f64::from(row) * 0.15;
      horizontal.push(horizontal_value);
      vertical.push(vertical_value);
      height.push(horizontal_value.sin() * vertical_value.cos());
    }
  }
  Ok(
    Dataset::new()
      .with_column("horizontal", horizontal)?
      .with_column("vertical", vertical)?
      .with_column("height", height)?,
  )
}

pub struct Noise(u64);

impl Noise {
  pub fn new() -> Self {
    Self(20270102)
  }

  pub fn uniform(&mut self) -> f64 {
    self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
    ((self.0 >> 11) as f64 + 0.5) / (1_u64 << 53) as f64
  }

  pub fn normal(&mut self) -> f64 {
    (-2.0 * self.uniform().ln()).sqrt() * (std::f64::consts::TAU * self.uniform()).cos()
  }
}
