use std::{fs, process::Command};

use serde_json::Value;

#[test]
fn writes_structured_logs_with_request_spans_and_flushes_on_exit() {
  let directory = tempfile::tempdir().expect("create temporary log directory");
  let output = Command::new(env!("CARGO_BIN_EXE_vector_tracing"))
    .env("LOG_DIR", directory.path())
    .env("RUST_LOG", "debug")
    .output()
    .expect("run demo");
  assert!(output.status.success(), "{:?}", output);

  let log_file = fs::read_dir(directory.path())
    .expect("read log directory")
    .next()
    .expect("log file exists")
    .expect("read log entry")
    .path();
  let contents = fs::read_to_string(log_file).expect("read JSON logs");
  let events: Vec<Value> = contents
    .lines()
    .map(|line| serde_json::from_str(line).expect("valid JSON event"))
    .collect();
  let stdout_events: Vec<Value> = output
    .stdout
    .split(|byte| *byte == b'\n')
    .filter(|line| !line.is_empty())
    .map(|line| serde_json::from_slice(line).expect("valid JSON on stdout"))
    .collect();
  assert_eq!(events, stdout_events);
  assert_eq!(events.first().unwrap()["message"], "application started");
  assert_eq!(events.last().unwrap()["message"], "application finished");
  assert_eq!(
    events
      .iter()
      .filter(|event| event["message"] == "request completed")
      .count(),
    5
  );
  let failure = events
    .iter()
    .find(|event| event["error_code"] == "DEMO_ERROR")
    .expect("simulated error event");
  assert_eq!(failure["level"], "ERROR");
  assert_eq!(failure["span"]["request_id"], 4);
  assert_eq!(failure["spans"][0]["service"], "vector_tracing");
}

#[test]
fn rust_log_filters_events() {
  let directory = tempfile::tempdir().expect("create temporary log directory");
  let output = Command::new(env!("CARGO_BIN_EXE_vector_tracing"))
    .env("LOG_DIR", directory.path())
    .env("RUST_LOG", "error")
    .output()
    .expect("run demo");
  assert!(output.status.success(), "{:?}", output);
  let events: Vec<Value> = String::from_utf8(output.stdout)
    .expect("UTF-8 logs")
    .lines()
    .map(|line| serde_json::from_str(line).expect("valid JSON event"))
    .collect();
  assert_eq!(events.len(), 1);
  assert_eq!(events[0]["level"], "ERROR");
}
