//! A broad, runnable showcase of what `nshs` does.
//!
//! `nshs` is an embeddable TypeScript compiler and virtual machine for Rust:
//! it type-checks TypeScript before running it, gives types meaning at run
//! time, runs the same source either in its interpreter or as JIT-compiled
//! native code, and lets Rust host code expose typed functions, classes and
//! async operations to TypeScript programs.
//!
//! Run every demo with `cargo run`, or pick one with `cargo run -- <name>`.
//! Run `cargo test` to assert the output of every demo.

pub mod clock;
pub mod demos;
pub mod gui;
pub mod host;

pub type DemoResult = Result<String, Box<dyn std::error::Error>>;

pub const TS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/ts");

pub fn ts_file(name: &str) -> String {
  std::fs::read_to_string(std::path::Path::new(TS_DIR).join(name))
    .unwrap_or_else(|e| panic!("read ts/{name}: {e}"))
}

pub fn section(title: &str, body: &str) -> String {
  let line = "=".repeat(72);
  format!("{line}\n{title}\n{line}\n{body}")
}
