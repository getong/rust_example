use anyhow::{Context, Result, bail};
use vrl::{
  compiler::{Program, TargetValue, TimeZone, runtime::Runtime, state::RuntimeState},
  diagnostic::Formatter,
  value::{Secrets, Value},
};

pub const DEFAULT_PROGRAM: &str = include_str!("../vrl/normalize.vrl");

pub struct VrlProcessor {
  program: Program,
  runtime: Runtime,
}

impl VrlProcessor {
  pub fn compile(source: &str) -> Result<Self> {
    let functions = vrl::stdlib::all();
    let compiled = vrl::compiler::compile(source, &functions).map_err(|diagnostics| {
      anyhow::anyhow!(
        "VRL compilation failed:{}",
        Formatter::new(source, diagnostics)
      )
    })?;
    if !compiled.warnings.is_empty() {
      eprintln!("VRL warnings:{}", Formatter::new(source, compiled.warnings));
    }
    Ok(Self {
      program: compiled.program,
      runtime: Runtime::new(RuntimeState::default()),
    })
  }

  pub fn transform(&mut self, event: serde_json::Value) -> Result<Value> {
    if !event.is_object() {
      bail!("expected a JSON object for a Vector log event");
    }
    let mut target = TargetValue {
      value: event.into(),
      metadata: Value::Object(Default::default()),
      secrets: Secrets::default(),
    };
    self.runtime.clear();
    self
      .runtime
      .resolve(&mut target, &self.program, &TimeZone::default())
      .context("VRL execution failed")?;
    Ok(target.value)
  }
}
