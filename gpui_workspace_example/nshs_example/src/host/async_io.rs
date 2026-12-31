//! Async host functions: Rust futures that TypeScript awaits as Promises.
//!
//! When a TypeScript program calls one of these, the VM starts the future
//! and returns a pending Promise. Driving the VM with
//! `Vm::block_on_idle()` / `Vm::run_until_idle()` polls the future and
//! settles the Promise (fulfilling it with the value or rejecting it with
//! the `HostError`).

use std::time::Duration;

use nshs::{HostError, HostModule};

pub fn module() -> HostModule {
  HostModule::new("host:async")
    .async_func("delay", |ms: f64| async move {
      if ms < 0.0 {
        return Err(HostError::range_error("negative delay"));
      }
      tokio::time::sleep(Duration::from_millis(ms.max(1.0) as u64)).await;
      Ok::<i32, HostError>(ms as i32)
    })
    .with_doc("Sleeps `ms` milliseconds and returns it.")
    .async_func("fetchRecord", |id: i32| async move {
      tokio::time::sleep(Duration::from_millis(3)).await;
      if id < 0 {
        return Err(HostError::msg("record not found"));
      }
      Ok::<String, HostError>(format!(
        r#"{{"id":{id},"name":"item-{id}","score":{}}}"#,
        id * 7
      ))
    })
    .with_doc("Simulates a JSON API returning one record.")
    .async_func("failLater", |message: String| async move {
      tokio::time::sleep(Duration::from_millis(2)).await;
      Err::<i32, HostError>(HostError::msg(message))
    })
    .with_doc("Rejects its Promise after a short delay.")
    .async_func("pipeline", |n: i32| async move {
      let mut total = 0;
      for i in 1 ..= n {
        tokio::time::sleep(Duration::from_millis(1)).await;
        total += i * i;
      }
      Ok::<i32, HostError>(total)
    })
}
