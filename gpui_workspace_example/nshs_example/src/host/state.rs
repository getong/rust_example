//! Stateful Rust objects exposed to TypeScript.
//!
//! `HostClass<T>` exposes a Rust struct as an opaque TypeScript class. The
//! object owns the Rust value, which is dropped when the VM collects it.
//! Also shows the lower-level `Vm::register_fn` raw API.

use nshs::{HostClass, HostModule, RuntimeError, Type, Vm};

#[derive(Debug, Default)]
pub struct Ledger {
  entries: Vec<(String, i32)>,
}

impl Ledger {
  pub fn balance(&self) -> i32 {
    self.entries.iter().map(|e| e.1).sum()
  }
}

pub fn ledger_module() -> nshs::HostModule {
  HostModule::new("host:state").class(
    HostClass::<Ledger>::new("Ledger")
      .constructor(|initial: i32| {
        let mut ledger = Ledger::default();
        if initial != 0 {
          ledger.entries.push(("opening".to_string(), initial));
        }
        ledger
      })
      .with_param_names(&["initial"])
      .method(
        "add",
        |c: &mut Ledger, label: String, amount: i32| -> Result<i32, nshs::HostError> {
          if amount == 0 {
            return Err(nshs::HostError::range_error("amount must not be zero"));
          }
          c.entries.push((label, amount));
          Ok(c.balance())
        },
      )
      .with_doc("Records a signed amount and returns the new balance.")
      .method("balance", |c: &mut Ledger| c.balance())
      .method("count", |c: &mut Ledger| c.entries.len() as i32)
      .method("summary", |c: &mut Ledger| -> String {
        c.entries
          .iter()
          .map(|(k, v)| format!("{k}={v}"))
          .collect::<Vec<_>>()
          .join(",")
      })
      .method("largest", |c: &mut Ledger| -> Option<i32> {
        c.entries.iter().map(|e| e.1.abs()).max()
      }),
  )
}

/// A global host function registered with the raw `Vm::register_fn` API:
/// receives `Raw` values and uses `HostCx` to read and allocate strings.
pub fn register_raw_globals(vm: &mut Vm) -> nshs::Result<()> {
  vm.register_fn("shout", &[Type::Str], Type::Str, |cx, args| {
    let text = cx.str(args[0]).to_uppercase() + "!";
    Ok(cx.alloc_str(&text))
  })?;
  vm.register_fn("failHost", &[], Type::Void, |_, _| {
    Err(RuntimeError::host("boom from a raw host function"))
  })?;
  Ok(())
}
