use std::future::Future;

use tokio::{
  task::{JoinHandle, JoinSet},
  time::{Duration, sleep},
};

pub fn spawn_supervised<F, Fut>(name: &'static str, mut task_factory: F) -> JoinHandle<()>
where
  F: FnMut() -> Fut + Send + 'static,
  Fut: Future<Output = ()> + Send + 'static,
{
  tokio::spawn(async move {
    let mut tasks = JoinSet::new();

    loop {
      tasks.spawn(task_factory());

      match tasks.join_next().await {
        Some(Ok(())) => {
          println!("[{name}] 任务正常退出，停止监控");
          break;
        }
        Some(Err(error)) if error.is_panic() => {
          eprintln!("[{name}] 发生 panic：{error}，1 秒后重启...");
          sleep(Duration::from_secs(1)).await;
        }
        Some(Err(error)) => {
          eprintln!("[{name}] 任务停止：{error}");
          break;
        }
        None => break,
      }
    }
  })
}

#[tokio::main]
async fn main() -> Result<(), tokio::task::JoinError> {
  let normal_task = spawn_supervised("normal-worker", || async {
    sleep(Duration::from_millis(100)).await;
    println!("[normal-worker] 工作完成");
  });

  let mut attempt = 0;
  let restarting_task = spawn_supervised("restarting-worker", move || {
    attempt += 1;
    let current_attempt = attempt;

    async move {
      println!("[restarting-worker] 第 {current_attempt} 次执行");
      sleep(Duration::from_millis(100)).await;

      if current_attempt < 3 {
        panic!("模拟第 {current_attempt} 次执行失败");
      }

      println!("[restarting-worker] 重启后工作完成");
    }
  });

  let (normal_result, restarting_result) = tokio::join!(normal_task, restarting_task);
  normal_result?;
  restarting_result?;

  let background_task = spawn_supervised("background-worker", || async {
    loop {
      println!("[background-worker] 正在运行");
      sleep(Duration::from_millis(200)).await;
    }
  });

  sleep(Duration::from_millis(550)).await;
  background_task.abort();

  match background_task.await {
    Err(error) if error.is_cancelled() => {
      println!("[background-worker] 监控已取消，子任务已收到终止请求");
    }
    result => result?,
  }

  println!("所有示例执行结束");
  Ok(())
}
