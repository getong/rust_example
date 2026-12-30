use std::time::Duration;

use task_supervisor::{CancellationToken, SupervisedTask, SupervisorBuilder, TaskResult, task_fn};
use tokio::sync::mpsc;

struct Consumer {
  rx: mpsc::Receiver<String>,
}

impl SupervisedTask for Consumer {
  async fn run(&mut self, cancel: CancellationToken) -> TaskResult {
    while let Some(msg) = cancel.run_until_cancelled(self.rx.recv()).await {
      let Some(msg) = msg else { return Ok(()) };
      println!("got {msg}");
    }
    Ok(())
  }
}

#[tokio::main]
async fn main() {
  let (_tx, rx) = mpsc::channel(64);

  let handle = SupervisorBuilder::new()
    .with_task("consumer", Consumer { rx })
    .with_task(
      "heartbeat",
      task_fn(|cancel| async move {
        cancel
          .run_until_cancelled(async {
            loop {
              tokio::time::sleep(Duration::from_secs(5)).await;
            }
          })
          .await;
        Ok(())
      }),
    )
    .spawn();

  tokio::signal::ctrl_c().await.unwrap();
  handle.shutdown().await.unwrap();
}
