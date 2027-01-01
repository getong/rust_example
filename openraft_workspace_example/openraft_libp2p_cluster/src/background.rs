use std::{
  io,
  sync::{Arc, LazyLock},
};

use tokio::sync::Semaphore;

const MAX_BULK_TASKS: usize = 4;
static BULK_TASKS: LazyLock<Arc<Semaphore>> =
  LazyLock::new(|| Arc::new(Semaphore::new(MAX_BULK_TASKS)));

#[derive(Clone, Copy)]
pub(crate) enum WorkClass {
  Foreground,
  Bulk,
}

pub(crate) async fn run<T, F>(class: WorkClass, work: F) -> io::Result<T>
where
  T: Send + 'static,
  F: FnOnce() -> T + Send + 'static,
{
  match class {
    WorkClass::Foreground => tokio::task::spawn_blocking(work)
      .await
      .map_err(io::Error::other),
    WorkClass::Bulk => bulk(work).await,
  }
}

pub(crate) async fn bulk<T, F>(work: F) -> io::Result<T>
where
  T: Send + 'static,
  F: FnOnce() -> T + Send + 'static,
{
  with_limit(BULK_TASKS.clone(), work).await
}

async fn with_limit<T, F>(limit: Arc<Semaphore>, work: F) -> io::Result<T>
where
  T: Send + 'static,
  F: FnOnce() -> T + Send + 'static,
{
  let permit = limit.acquire_owned().await.map_err(io::Error::other)?;
  tokio::task::spawn_blocking(move || {
    let _permit = permit;
    work()
  })
  .await
  .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
  use std::{sync::mpsc, time::Duration};

  use super::*;

  #[tokio::test(flavor = "current_thread")]
  async fn bulk_work_does_not_block_the_async_worker() {
    let async_thread = std::thread::current().id();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let worker = tokio::spawn(bulk(move || {
      assert_ne!(std::thread::current().id(), async_thread);
      started_tx.send(()).unwrap();
      release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    tokio::time::timeout(Duration::from_secs(2), started_rx)
      .await
      .unwrap()
      .unwrap();
    tokio::time::timeout(Duration::from_secs(2), tokio::spawn(async { 42 }))
      .await
      .unwrap()
      .unwrap();
    release_tx.send(()).unwrap();
    worker.await.unwrap().unwrap();
  }

  #[tokio::test(flavor = "current_thread")]
  async fn cancelled_waiter_keeps_running_work_bounded_and_foreground_available() {
    let limit = Arc::new(Semaphore::new(1));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let first = tokio::spawn(with_limit(limit.clone(), move || {
      started_tx.send(()).unwrap();
      release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    started_rx.await.unwrap();
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    assert_eq!(limit.available_permits(), 0);

    let (second_tx, mut second_rx) = tokio::sync::oneshot::channel();
    let second = tokio::spawn(with_limit(limit.clone(), move || {
      second_tx.send(()).unwrap()
    }));
    tokio::task::yield_now().await;
    assert!(matches!(
      second_rx.try_recv(),
      Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    assert_eq!(
      tokio::time::timeout(Duration::from_secs(2), run(WorkClass::Foreground, || 7))
        .await
        .unwrap()
        .unwrap(),
      7
    );
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), second)
      .await
      .unwrap()
      .unwrap()
      .unwrap();
    second_rx.await.unwrap();
    assert_eq!(limit.available_permits(), 1);
  }
}
