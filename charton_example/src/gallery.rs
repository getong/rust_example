use std::{fs, path::Path};

use serde::Serialize;

use crate::{
  Result,
  export::{Record, Table, write_json},
};

#[derive(Serialize)]
struct Manifest<'data> {
  charton_version: &'static str,
  examples: &'data [Record],
  tables: &'data [Table],
}

pub fn write(directory: &Path, examples: &[Record], tables: &[Table]) -> Result<()> {
  let manifest = Manifest {
    charton_version: "0.10.1",
    examples,
    tables,
  };
  write_json(&directory.join("manifest.json"), &manifest)?;
  let json = serde_json::to_string(&manifest)?.replace('<', "\\u003c");
  let page = include_str!("gallery.html").replace("__GALLERY_DATA__", &json);
  fs::write(directory.join("index.html"), page)?;
  fs::write(directory.join("gallery.css"), include_str!("gallery.css"))?;
  fs::write(directory.join("gallery.js"), include_str!("gallery.js"))?;
  Ok(())
}
