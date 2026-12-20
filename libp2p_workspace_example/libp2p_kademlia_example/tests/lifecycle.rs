use std::{
  io::{BufRead, BufReader, Write},
  path::Path,
  process::{Child, Command, Stdio},
  sync::mpsc::{self, Receiver},
  time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

struct Node {
  process: Child,
  output: Receiver<String>,
}

impl Node {
  fn start(directory: &Path) -> Result<Self> {
    let mut process = Command::new(env!("CARGO_BIN_EXE_libp2p_kademlia_example"))
      .arg("--data-dir")
      .arg(directory)
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .stderr(Stdio::inherit())
      .spawn()?;
    let stdout = process.stdout.take().context("missing child stdout")?;
    let (sender, output) = mpsc::channel();
    std::thread::spawn(move || {
      for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        if sender.send(line).is_err() {
          break;
        }
      }
    });
    Ok(Self { process, output })
  }

  fn wait_for(&self, text: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
      let line = self
        .output
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .with_context(|| format!("waiting for node output containing {text}"))?;
      if line.contains(text) {
        return Ok(line);
      }
    }
  }

  fn send(&mut self, command: &str) -> Result<()> {
    writeln!(
      self.process.stdin.as_mut().context("missing child stdin")?,
      "{command}"
    )?;
    Ok(())
  }

  fn wait_for_exit(&mut self) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
      if let Some(status) = self.process.try_wait()? {
        ensure!(status.success(), "node failed: {status}");
        return Ok(());
      }
      ensure!(
        Instant::now() < deadline,
        "node did not exit with stdin still open"
      );
      std::thread::sleep(Duration::from_millis(20));
    }
  }
}

impl Drop for Node {
  fn drop(&mut self) {
    let _ = self.process.kill();
    let _ = self.process.wait();
  }
}

#[test]
fn quit_and_eof_release_database_and_preserve_identity() -> Result<()> {
  let directory = tempfile::tempdir()?;
  let mut first = Node::start(directory.path())?;
  let identity = first.wait_for("节点ID:")?;
  first.send("PUT greeting hello")?;
  first.wait_for("本地记录已保存")?;
  first.send("QUIT")?;
  first.wait_for_exit()?;

  let mut second = Node::start(directory.path())?;
  assert_eq!(second.wait_for("节点ID:")?, identity);
  second.send("GET greeting")?;
  second.wait_for("FoundRecord")?;
  drop(second.process.stdin.take());
  second.wait_for_exit()?;
  Ok(())
}

#[cfg(unix)]
#[test]
fn signals_exit_with_open_stdin_and_allow_immediate_restart() -> Result<()> {
  let directory = tempfile::tempdir()?;
  let mut identity = None;
  for signal in ["-TERM", "-INT"] {
    let mut node = Node::start(directory.path())?;
    let current = node.wait_for("节点ID:")?;
    if let Some(expected) = &identity {
      assert_eq!(expected, &current);
    } else {
      identity = Some(current);
    }
    node.wait_for("本地监听地址:")?;
    ensure!(
      Command::new("kill")
        .arg(signal)
        .arg(node.process.id().to_string())
        .status()?
        .success(),
      "send signal"
    );
    node.wait_for_exit()?;
  }
  Ok(())
}

#[test]
fn abrupt_exit_recovers_acknowledged_records_and_providers() -> Result<()> {
  let directory = tempfile::tempdir()?;
  let mut first = Node::start(directory.path())?;
  let identity = first.wait_for("节点ID:")?;
  first.send("PUT crash-safe value")?;
  first.wait_for("本地记录已保存")?;
  first.send("PUT_PROVIDER crash-safe")?;
  first.wait_for("本地 provider 已保存")?;
  first.process.kill()?;
  first.process.wait()?;

  let mut second = Node::start(directory.path())?;
  assert_eq!(second.wait_for("节点ID:")?, identity);
  second.send("GET crash-safe")?;
  second.wait_for("FoundRecord")?;
  second.send("GET_PROVIDERS crash-safe")?;
  second.wait_for("FoundProviders")?;
  second.send("QUIT")?;
  second.wait_for_exit()?;
  Ok(())
}
