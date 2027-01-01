use std::{collections::HashSet, env, io, path::PathBuf};

use crate::{Result, charts::Example};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Backend {
  Cpu,
  Wgpu,
}

pub struct Options {
  pub output: PathBuf,
  pub backend: Backend,
  pub png: bool,
  pub pdf: bool,
  pub scale: f32,
  pub list: bool,
  only: HashSet<String>,
  category: Option<String>,
}

impl Options {
  pub fn parse() -> Result<Option<Self>> {
    let mut options = Self {
      output: PathBuf::from("gallery"),
      backend: Backend::Cpu,
      png: true,
      pdf: true,
      scale: 1.0,
      list: false,
      only: HashSet::new(),
      category: None,
    };
    let mut arguments = env::args().skip(1);
    while let Some(argument) = arguments.next() {
      if argument == "--help" || argument == "-h" {
        println!("{}", include_str!("help.txt"));
        return Ok(None);
      }
      if argument == "--list" {
        options.list = true;
        continue;
      }
      let value = match argument.as_str() {
        "--output" | "--backend" | "--format" | "--scale" | "--only" | "--category" => arguments
          .next()
          .ok_or_else(|| io::Error::other(format!("{argument} 缺少参数")))?,
        _ => {
          return Err(
            io::Error::other(format!("未知参数：{argument}，使用 --help 查看用法")).into(),
          );
        }
      };
      match argument.as_str() {
        "--output" => options.output = PathBuf::from(value),
        "--backend" => {
          options.backend = match value.as_str() {
            "cpu" => Backend::Cpu,
            "wgpu" => Backend::Wgpu,
            _ => return Err(io::Error::other("--backend 只能是 cpu 或 wgpu").into()),
          }
        }
        "--format" => match value.as_str() {
          "svg" => {
            options.png = false;
            options.pdf = false;
          }
          "png" => {
            options.png = true;
            options.pdf = false;
          }
          "pdf" => {
            options.png = false;
            options.pdf = true;
          }
          "all" => {
            options.png = true;
            options.pdf = true;
          }
          _ => return Err(io::Error::other("--format 只能是 svg、png、pdf 或 all").into()),
        },
        "--scale" => {
          options.scale = value.parse()?;
          if !options.scale.is_finite() || !(0.25 ..= 4.0).contains(&options.scale) {
            return Err(io::Error::other("--scale 必须在 0.25 到 4 之间").into());
          }
        }
        "--only" => {
          for id in value.split(',') {
            if id.trim().is_empty() {
              return Err(io::Error::other("--only 不能包含空名称").into());
            }
            options.only.insert(id.trim().to_owned());
          }
        }
        "--category" => options.category = Some(value),
        _ => unreachable!(),
      }
    }
    Ok(Some(options))
  }

  pub fn matches(&self, example: &Example) -> bool {
    (self.only.is_empty() || self.only.contains(example.id))
      && self
        .category
        .as_deref()
        .is_none_or(|category| category == example.category)
  }

  pub fn validate_selection(&self, examples: &[Example]) -> Result<()> {
    for id in &self.only {
      if !examples.iter().any(|example| example.id == id) {
        return Err(io::Error::other(format!("未知示例：{id}，使用 --list 查看可用名称")).into());
      }
    }
    if let Some(category) = &self.category
      && !examples.iter().any(|example| example.category == category)
    {
      return Err(
        io::Error::other(format!("未知分类：{category}，使用 --list 查看可用分类")).into(),
      );
    }
    Ok(())
  }

  pub fn validate_backend(&self) -> Result<()> {
    if self.backend == Backend::Wgpu {
      if !cfg!(feature = "wgpu") {
        return Err(
          io::Error::other("请启用 wgpu feature：cargo run --features wgpu -- --backend wgpu")
            .into(),
        );
      }
      if !self.png {
        return Err(
          io::Error::other("wgpu 用于 PNG 渲染，请同时使用 --format png 或 --format all").into(),
        );
      }
    }
    Ok(())
  }
}
