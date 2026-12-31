//! A `#[ts_module]` written entirely with nshs's procedural macros.
//!
//! `#[ts_fn]` converts between Rust and TypeScript types automatically,
//! turns doc comments into `.d.ts` documentation, and translates
//! `HostError` into thrown JavaScript errors.

#[allow(unused_imports)]
use nshs::{ts_fn, ts_module, HostCx, HostError};

#[allow(clippy::module_inception)]
#[ts_module(name = "host:math")]
pub mod math {
  use super::*;

  /// Clamps `x` into `lo..=hi`.
  #[ts_fn]
  pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    x.max(lo).min(hi)
  }

  /// Number of UTF-8 bytes of `s`.
  #[ts_fn]
  pub fn byte_len(s: &str) -> i32 {
    s.len() as i32
  }

  /// Repeats `s` `count` times, failing for a negative count.
  #[ts_fn]
  pub fn repeat_text(s: &str, count: i32) -> Result<String, HostError> {
    if count < 0 {
      return Err(HostError::range_error("negative count"));
    }
    Ok(s.repeat(count as usize))
  }

  /// Joins words with a separator.
  #[ts_fn(name = "join")]
  pub fn join_words(words: Vec<String>, sep: &str) -> String {
    words.join(sep)
  }

  /// Greatest common divisor of two non-negative integers.
  #[ts_fn]
  pub fn gcd(mut a: i32, mut b: i32) -> Result<i32, HostError> {
    if a < 0 || b < 0 {
      return Err(HostError::range_error("gcd needs non-negative arguments"));
    }
    while b != 0 {
      (a, b) = (b, a % b);
    }
    Ok(a)
  }

  /// Trial-division primality test.
  #[ts_fn]
  pub fn is_prime(n: i32) -> bool {
    if n < 2 {
      return false;
    }
    let mut d = 2;
    while d * d <= n {
      if n % d == 0 {
        return false;
      }
      d += 1;
    }
    true
  }

  /// First element of `xs`, or `null` when empty (`Option<T>` maps to `T | null`).
  #[ts_fn]
  pub fn first_or_null(xs: Vec<f64>) -> Option<f64> {
    xs.first().copied()
  }

  /// Prefixes `s` with the per-VM string stored with `Vm::set_data`.
  #[ts_fn]
  pub fn prefix(cx: &mut HostCx, s: &str) -> String {
    let mark = cx.data::<String>().cloned().unwrap_or_default();
    format!("{mark}{s}")
  }

  /// An async host function: TypeScript sees `Promise<number>`.
  #[ts_fn]
  pub async fn square_later(n: i32) -> Result<i32, HostError> {
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    Ok(n * n)
  }

  /// Not exported: no `#[ts_fn]`.
  pub fn helper() -> i32 {
    7
  }
}

#[cfg(test)]
mod tests {
  #[test]
  fn helper_stays_rust_only() {
    assert_eq!(super::math::helper(), 7);
  }
}
