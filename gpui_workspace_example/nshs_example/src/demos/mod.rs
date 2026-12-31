pub mod async_demo;
pub mod basics;
pub mod binary;
pub mod diagnostics;
pub mod engines;
pub mod gc;
pub mod host_bridge;
pub mod js_output;
pub mod language;
pub mod modules;
pub mod stdlib;

use crate::DemoResult;

pub struct Demo {
  pub name: &'static str,
  pub title: &'static str,
  pub run: fn() -> DemoResult,
}

pub const DEMOS: &[Demo] = &[
  Demo {
    name: "basics",
    title: "1. Embedding, typed Rust <-> TS calls and host registrations",
    run: basics::run,
  },
  Demo {
    name: "language",
    title: "2. TypeScript language features checked and executed by nshs",
    run: language::run,
  },
  Demo {
    name: "diagnostics",
    title: "3. Compile-time diagnostics, perf report and run-time type checks",
    run: diagnostics::run,
  },
  Demo {
    name: "host_bridge",
    title: "4. Rust extensions: macros, classes, callbacks, rooted handlers, declarations",
    run: host_bridge::run,
  },
  Demo {
    name: "async_demo",
    title: "5. Async host functions, Promise combinators, timers and fake clock",
    run: async_demo::run,
  },
  Demo {
    name: "engines",
    title: "6. JIT vs interpreter, compilation tiers, fuel, interrupts and heap limits",
    run: engines::run,
  },
  Demo {
    name: "gc",
    title: "7. Garbage collection: incremental vs stop-the-world, stats and heap dump",
    run: gc::run,
  },
  Demo {
    name: "binary",
    title: "8. Ahead-of-time .nshsc binary modules, stripping MIR and bindgen",
    run: binary::run,
  },
  Demo {
    name: "js_output",
    title: "9. Compiling TypeScript to JavaScript for a browser engine",
    run: js_output::run,
  },
  Demo {
    name: "stdlib",
    title: "10. Standard library extensions (path, os, fs, crypto, zlib, url, events)",
    run: stdlib::run,
  },
  Demo {
    name: "modules",
    title: "11. Virtual TS modules, multi-file imports and declarations round-trip",
    run: modules::run,
  },
];

pub fn find(name: &str) -> Option<&'static Demo> {
  DEMOS.iter().find(|d| d.name == name)
}
