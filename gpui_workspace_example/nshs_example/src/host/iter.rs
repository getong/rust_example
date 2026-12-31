//! Host functions that call back into TypeScript.
//!
//! `TsFunc<(A,), R>` is a typed TypeScript function value received by a host
//! function. It can be called immediately with `f.call(cx, args)`, or pinned
//! with `Root::new(cx, &f)` so Rust can invoke it across later calls.

use nshs::{AnyValue, HostCx, HostError, HostModule, Root, TsFunc};

#[derive(Default)]
pub struct Handlers {
  pub callbacks: Vec<Root<TsFunc<(String,), i32>>>,
}

pub fn module() -> HostModule {
  HostModule::new("host:iter")
    .func(
      "forEach",
      |cx: &mut HostCx, xs: Vec<i32>, f: TsFunc<(i32,), ()>| -> Result<(), HostError> {
        for x in xs {
          f.call(cx, (x,))?;
        }
        Ok(())
      },
    )
    .with_param_names(&["xs", "f"])
    .with_doc("Calls `f` for each number in `xs`.")
    .func(
      "map",
      |cx: &mut HostCx, xs: Vec<String>, f: TsFunc<(String,), String>| {
        xs.into_iter()
          .map(|x| f.call(cx, (x,)))
          .collect::<Result<Vec<String>, HostError>>()
      },
    )
    .func("onEvent", |cx: &mut HostCx, f: TsFunc<(String,), i32>| {
      let root = Root::new(cx, &f);
      cx.data::<Handlers>()
        .expect("Handlers registered with Vm::set_data")
        .callbacks
        .push(root);
    })
    .func(
      "mapValues",
      |cx: &mut HostCx, o: AnyValue, f: AnyValue| -> AnyValue {
        let out = AnyValue::object(cx, &[]);
        let _root = Root::new(cx, &out);
        for key in o.keys(cx) {
          let value = o.get(cx, &key).unwrap_or(AnyValue::UNDEFINED);
          let made = f.call(cx, &[value]).unwrap_or(AnyValue::NULL);
          let _ = out.set(cx, &key, made);
        }
        out
      },
    )
    .with_doc("Calls a JS function through an `any` value to map an object's fields.")
    .func("typeName", |cx: &mut HostCx, v: AnyValue| -> String {
      let value = v.read(cx);
      format!("{:?}", value.view())
    })
}
