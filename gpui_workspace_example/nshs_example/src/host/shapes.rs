//! A host class written with `#[ts_class]`: Rust structs become opaque
//! TypeScript classes whose methods run Rust code.

#[allow(unused_imports)]
use nshs::{ts_class, ts_constructor, ts_fn, ts_module, HostError, HostRef};

#[allow(clippy::module_inception)]
#[ts_module(name = "host:shapes")]
pub mod shapes {
  use super::*;

  pub struct Rect {
    w: f64,
    h: f64,
  }

  #[ts_class(name = "Rect")]
  impl Rect {
    /// Creates a `w` by `h` rectangle; rejects negative sizes.
    #[ts_constructor]
    pub fn new(w: f64, h: f64) -> Result<Self, HostError> {
      if w < 0.0 || h < 0.0 {
        return Err(HostError::range_error("negative size"));
      }
      Ok(Rect { w, h })
    }

    /// Area in square units.
    pub fn area(&self) -> f64 {
      self.w * self.h
    }

    /// Perimeter in units.
    pub fn perimeter(&self) -> f64 {
      2.0 * (self.w + self.h)
    }

    /// Scales both sides by `k`.
    pub fn scale_by(&mut self, k: f64) {
      self.w *= k;
      self.h *= k;
    }

    /// Formats the rectangle with a label.
    pub fn describe(&self, label: &str) -> String {
      format!("{label}: {}x{}", self.w, self.h)
    }

    /// Compares with another `Rect` passed by host reference.
    pub fn same_size(&self, other: HostRef<Rect>) -> bool {
      self.w == other.w && self.h == other.h
    }
  }

  /// Unit length, exported as a plain function alongside the class.
  #[ts_fn]
  pub fn unit() -> f64 {
    1.0
  }
}
