use std::{
  io::Write,
  process::{Command, Stdio},
};

use serde_json::json;
use vrl_example::{DEFAULT_PROGRAM, VrlProcessor};

#[test]
fn normalizes_vector_events_and_preserves_spans() {
  let mut processor = VrlProcessor::compile(DEFAULT_PROGRAM).unwrap();
  let input = json!({
    "timestamp": "2026-12-23T09:00:00Z", "level": "INFO", "message": "request completed",
    "status_code": "500", "collector": "vector", "service": "orders",
    "span": {"request_id": 4, "http.method": "GET", "http.path": "/demo"},
    "spans": [{"service": "orders"}]
  });
  let output = serde_json::to_value(processor.transform(input.clone()).unwrap()).unwrap();
  assert_eq!(output["level"], "info");
  assert_eq!(output["status_code"], 500);
  assert_eq!(output["status_class"], "server_error");
  assert_eq!(output["is_error"], true);
  assert_eq!(output["request_id"], 4);
  assert_eq!(output["http_method"], "GET");
  assert_eq!(output["http_path"], "/demo");
  assert_eq!(output["service"], "orders");
  assert_eq!(output["collector"], "vector");
  assert_eq!(output["processed_by"], "vrl");
  assert_eq!(output["spans"], input["spans"]);
}

#[test]
fn repeated_events_do_not_leak_fields_and_runtime_recovers_after_failure() {
  let mut processor = VrlProcessor::compile(DEFAULT_PROGRAM).unwrap();
  for status in [json!("bad-status"), json!(99), json!(600)] {
    assert!(processor.transform(json!({
      "timestamp": "2026-12-23T09:00:00Z", "level": "INFO", "message": "bad", "status_code": status
    })).is_err());
  }
  let success = processor
    .transform(json!({
      "timestamp": "2026-12-23T09:00:00Z", "level": "INFO", "message": "ok", "status_code": 200
    }))
    .unwrap();
  let success = serde_json::to_value(success).unwrap();
  assert_eq!(success["status_class"], "success");
  assert_eq!(success["is_error"], false);
  let event = processor
    .transform(json!({
      "timestamp": "2026-12-23T09:00:00Z", "level": "ERROR", "message": "failure"
    }))
    .unwrap();
  let event = serde_json::to_value(event).unwrap();
  assert_eq!(event["is_error"], true);
  assert!(event.get("status_class").is_none());
}

#[test]
fn returns_the_modified_event_instead_of_the_last_expression() {
  let mut processor = VrlProcessor::compile(".answer = 42\ntrue").unwrap();
  let result = processor.transform(json!({"message": "hello"})).unwrap();
  assert_eq!(
    serde_json::to_value(result).unwrap(),
    json!({"message": "hello", "answer": 42})
  );
  assert!(processor.transform(json!([])).is_err());
}

#[test]
fn invalid_program_has_compilation_diagnostics() {
  let result = VrlProcessor::compile(". = parse_json!(");
  let error = result.err().unwrap().to_string();
  assert!(error.contains("VRL compilation failed"));
  assert!(error.contains("error[E"));
}

#[test]
fn cli_defaults_to_sample_events_and_reports_input_line_errors() {
  let output = Command::new(env!("CARGO_BIN_EXE_vrl_example"))
    .output()
    .unwrap();
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  let events: Vec<serde_json::Value> = String::from_utf8(output.stdout)
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str(line).unwrap())
    .collect();
  assert_eq!(events.len(), 4);
  assert_eq!(events[1]["status_class"], "success");
  assert_eq!(events[3]["is_error"], true);

  let mut child = Command::new(env!("CARGO_BIN_EXE_vrl_example"))
    .arg("-")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  child
    .stdin
    .take()
    .unwrap()
    .write_all(b"\nnot-json\n")
    .unwrap();
  let output = child.wait_with_output().unwrap();
  assert!(!output.status.success());
  assert!(output.stdout.is_empty());
  assert!(String::from_utf8_lossy(&output.stderr).contains("stdin:2"));
}
