use std::{
  net::SocketAddr,
  sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
  },
  time::{SystemTime, UNIX_EPOCH},
};

use axum::{
  Router,
  body::{Body, to_bytes},
  extract::ConnectInfo,
  http::{Request, StatusCode},
  middleware,
  routing::any,
};
use openraft_libp2p_cluster::http::security::{HttpOptions, HttpSecurity};
use tower::ServiceExt;

fn token(role: &str) -> String {
  format!("credential-{role}-012345678901234567890123456789")
}

async fn security() -> anyhow::Result<Arc<HttpSecurity>> {
  let directory = tempfile::tempdir()?;
  let file = directory.path().join("credentials.json");
  let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 3600;
  let credentials: Vec<_> = ["reader", "writer", "tasks", "admin", "recovery"].into_iter().map(|role| sonic_rs::json!({ "subject": role, "role": role, "token": token(role), "expires_unix_secs": expires })).collect();
  std::fs::write(&file, sonic_rs::to_vec(&credentials)?)?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
  }
  Ok(Arc::new(
    HttpSecurity::load(
      HttpOptions {
        http_auth_file: Some(file),
        ..Default::default()
      },
      "127.0.0.1:3000".parse()?,
    )
    .await?,
  ))
}

#[cfg(unix)]
#[tokio::test]
async fn secret_files_reject_broad_permissions_and_symlinks() -> anyhow::Result<()> {
  use std::os::unix::fs::{PermissionsExt, symlink};
  let directory = tempfile::tempdir()?;
  let file = directory.path().join("credentials.json");
  let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 3600;
  std::fs::write(
    &file,
    sonic_rs::to_vec(&sonic_rs::json!([
      {"subject":"admin", "role":"admin", "token":token("admin"), "expires_unix_secs":expires}
    ]))?,
  )?;
  std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644))?;
  let address = "127.0.0.1:3000".parse()?;
  let options = HttpOptions {
    http_auth_file: Some(file.clone()),
    ..Default::default()
  };
  assert!(HttpSecurity::load(options.clone(), address).await.is_err());
  let relaxed = HttpOptions {
    http_allow_insecure_secret_permissions: true,
    ..options.clone()
  };
  assert!(HttpSecurity::load(relaxed.clone(), address).await.is_ok());
  std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
  assert!(HttpSecurity::load(options, address).await.is_ok());
  let link = directory.path().join("link.json");
  symlink(&file, &link)?;
  assert!(
    HttpSecurity::load(
      HttpOptions {
        http_auth_file: Some(link),
        ..relaxed
      },
      address
    )
    .await
    .is_err()
  );
  Ok(())
}

fn app(security: Arc<HttpSecurity>) -> Router {
  Router::new()
    .fallback(any(|| async { "accepted" }))
    .layer(middleware::from_fn_with_state(
      security,
      openraft_libp2p_cluster::http::security::guard,
    ))
}

#[tokio::test]
async fn credential_rotation_accepts_overlap_then_revokes_old_token_after_reload()
-> anyhow::Result<()> {
  use std::io::Write;
  let directory = tempfile::tempdir()?;
  let file = directory.path().join("identities.json");
  let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 3600;
  let old = sonic_rs::json!({"subject":"admin", "role":"admin", "token":token("admin"), "expires_unix_secs":expires});
  let new = sonic_rs::json!({"subject":"new-admin", "role":"admin", "token":token("new-admin"), "expires_unix_secs":expires});
  let publish = |identities: &[sonic_rs::Value]| -> anyhow::Result<()> {
    let mut staging = tempfile::NamedTempFile::new_in(directory.path())?;
    staging.write_all(&sonic_rs::to_vec(identities)?)?;
    staging.as_file().sync_all()?;
    staging.persist(&file).map_err(|error| error.error)?;
    Ok(())
  };
  let options = HttpOptions {
    http_auth_file: Some(file.clone()),
    ..Default::default()
  };
  let address = "127.0.0.1:3000".parse()?;
  publish(std::slice::from_ref(&old))?;
  let initial = Arc::new(HttpSecurity::load(options.clone(), address).await?);
  publish(&[old, new.clone()])?;
  let overlap = Arc::new(HttpSecurity::load(options.clone(), address).await?);
  for role in ["admin", "new-admin"] {
    assert_eq!(
      app(overlap.clone())
        .oneshot(request("GET", "/config", Some(role)))
        .await?
        .status(),
      StatusCode::OK
    );
  }
  publish(&[new])?;
  let rotated = Arc::new(HttpSecurity::load(options.clone(), address).await?);
  assert_eq!(
    app(rotated.clone())
      .oneshot(request("GET", "/config", Some("admin")))
      .await?
      .status(),
    StatusCode::UNAUTHORIZED
  );
  assert_eq!(
    app(rotated.clone())
      .oneshot(request("GET", "/config", Some("new-admin")))
      .await?
      .status(),
    StatusCode::OK
  );
  assert_eq!(
    app(initial)
      .oneshot(request("GET", "/config", Some("admin")))
      .await?
      .status(),
    StatusCode::OK
  );
  publish(&[])?;
  assert!(HttpSecurity::load(options, address).await.is_err());
  assert_eq!(
    app(rotated)
      .oneshot(request("GET", "/config", Some("new-admin")))
      .await?
      .status(),
    StatusCode::OK
  );
  Ok(())
}

fn request(method: &str, path: &str, role: Option<&str>) -> Request<Body> {
  let mut builder = Request::builder().method(method).uri(path);
  if let Some(role) = role {
    builder = builder.header("authorization", format!("Bearer {}", token(role)));
  }
  let mut request = builder.body(Body::empty()).expect("valid test request");
  request.extensions_mut().insert(ConnectInfo(
    "127.0.0.1:45000"
      .parse::<SocketAddr>()
      .expect("test address"),
  ));
  request
}

#[tokio::test]
async fn every_sensitive_route_rejects_missing_and_business_credentials() -> anyhow::Result<()> {
  let routes = [
    ("POST", "/openraft/membership/add"),
    ("POST", "/openraft/membership/remove"),
    ("POST", "/openraft/membership/batch"),
    ("POST", "/openraft/membership/replace"),
    ("POST", "/config"),
    ("GET", "/config"),
    ("POST", "/metadata/cluster"),
    ("POST", "/sync/snapshot"),
    ("POST", "/shards/split"),
    ("POST", "/shards/move"),
    ("POST", "/shards/merge"),
    ("GET", "/shards/topology"),
    ("GET", "/shards/operations/test-key"),
    ("GET", "/shards/capacity"),
    ("POST", "/shards/policy"),
    ("GET", "/shards/resources"),
    ("POST", "/shards/cleanup"),
    ("POST", "/future-management-route"),
  ];
  for (method, path) in routes {
    for (role, expected) in [
      (None, StatusCode::UNAUTHORIZED),
      (Some("writer"), StatusCode::FORBIDDEN),
      (Some("reader"), StatusCode::FORBIDDEN),
      (Some("tasks"), StatusCode::FORBIDDEN),
    ] {
      let response = app(security().await?)
        .oneshot(request(method, path, role))
        .await?;
      assert_eq!(response.status(), expected, "{method} {path} {role:?}");
      assert!(response.headers().contains_key("x-request-id"));
    }
  }
  Ok(())
}

#[tokio::test]
async fn roles_separate_data_tasks_and_raw_storage() -> anyhow::Result<()> {
  for (method, path, role, expected) in [
    ("POST", "/read", "reader", StatusCode::OK),
    ("POST", "/scan", "reader", StatusCode::OK),
    ("POST", "/scan", "writer", StatusCode::OK),
    ("POST", "/write", "reader", StatusCode::FORBIDDEN),
    ("POST", "/write", "writer", StatusCode::OK),
    ("POST", "/tasks/push", "writer", StatusCode::FORBIDDEN),
    ("POST", "/tasks/push", "tasks", StatusCode::OK),
    ("GET", "/rocksdb/entries", "writer", StatusCode::FORBIDDEN),
    ("GET", "/rocksdb/entries", "reader", StatusCode::OK),
    ("POST", "/config", "admin", StatusCode::OK),
    ("POST", "/config", "recovery", StatusCode::OK),
  ] {
    assert_eq!(
      app(security().await?)
        .oneshot(request(method, path, Some(role)))
        .await?
        .status(),
      expected,
      "{path} {role}"
    );
  }
  Ok(())
}

#[test]
fn insecure_transport_requires_explicit_bounded_configuration() -> anyhow::Result<()> {
  let remote = "0.0.0.0:3000".parse()?;
  assert!(HttpOptions::default().validate(remote).is_err());
  let mut options = HttpOptions {
    http_auth_file: Some("credentials.json".into()),
    ..Default::default()
  };
  assert!(options.validate(remote).is_err());
  options.http_allow_plaintext = true;
  assert!(options.validate(remote).is_ok());
  options.http_insecure_development = true;
  assert!(options.validate(remote).is_err());
  assert!(options.validate("127.0.0.1:3000".parse()?).is_ok());
  options.http_tls_cert = Some("cert.pem".into());
  assert!(options.validate("127.0.0.1:3000".parse()?).is_err());
  Ok(())
}

#[tokio::test]
async fn spoofed_forwarding_headers_do_not_bypass_source_budget() -> anyhow::Result<()> {
  let app = app(security().await?);
  for index in 0 .. 10 {
    let mut request = request("POST", "/config", None);
    request
      .headers_mut()
      .insert("x-forwarded-for", format!("10.0.0.{index}").parse()?);
    assert_eq!(
      app.clone().oneshot(request).await?.status(),
      StatusCode::UNAUTHORIZED
    );
  }
  let response = app.oneshot(request("POST", "/config", None)).await?;
  assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
  assert_eq!(response.headers()["retry-after"], "60");
  Ok(())
}

#[tokio::test]
async fn health_remains_available_and_bearer_is_never_reflected() -> anyhow::Result<()> {
  let app = app(security().await?);
  assert_eq!(
    app
      .clone()
      .oneshot(request("GET", "/health", None))
      .await?
      .status(),
    StatusCode::OK
  );
  let mut request = request("POST", "/config", None);
  let secret = "Bearer secret-value-that-must-never-appear-in-response";
  request
    .headers_mut()
    .insert("authorization", secret.parse()?);
  let response = app.oneshot(request).await?;
  let body = to_bytes(response.into_body(), 1024).await?;
  assert!(!String::from_utf8_lossy(&body).contains("secret-value"));
  Ok(())
}

#[tokio::test]
async fn migration_idempotency_replays_response_and_rejects_different_body() -> anyhow::Result<()> {
  let hits = Arc::new(AtomicUsize::new(0));
  let counter = hits.clone();
  let app = Router::new()
    .route(
      "/shards/split",
      any(move || {
        let counter = counter.clone();
        async move {
          counter.fetch_add(1, Ordering::SeqCst);
          "created"
        }
      }),
    )
    .layer(middleware::from_fn_with_state(
      security().await?,
      openraft_libp2p_cluster::http::security::guard,
    ));
  let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
  for (body, expected) in [
    ("one", StatusCode::OK),
    ("one", StatusCode::OK),
    ("two", StatusCode::CONFLICT),
  ] {
    let mut request = request("POST", "/shards/split", Some("admin"));
    request
      .headers_mut()
      .insert("idempotency-key", "test-operation".parse()?);
    request
      .headers_mut()
      .insert("x-operation-timestamp", now.to_string().parse()?);
    *request.body_mut() = Body::from(body);
    assert_eq!(app.clone().oneshot(request).await?.status(), expected);
  }
  assert_eq!(hits.load(Ordering::SeqCst), 1);
  Ok(())
}

#[tokio::test]
async fn transient_migration_failure_can_retry_with_the_same_operation_identity()
-> anyhow::Result<()> {
  use axum::response::IntoResponse;
  use openraft_libp2p_cluster::http::security::MigrationOperation;

  let hits = Arc::new(AtomicUsize::new(0));
  let counter = hits.clone();
  let app = Router::new()
    .route(
      "/shards/move",
      any(
        move |axum::Extension(operation): axum::Extension<MigrationOperation>| {
          let counter = counter.clone();
          async move {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
              (StatusCode::SERVICE_UNAVAILABLE, operation.0).into_response()
            } else {
              (StatusCode::OK, operation.0).into_response()
            }
          }
        },
      ),
    )
    .layer(middleware::from_fn_with_state(
      security().await?,
      openraft_libp2p_cluster::http::security::guard,
    ));
  let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
  let mut identities = Vec::new();
  for expected in [
    StatusCode::SERVICE_UNAVAILABLE,
    StatusCode::OK,
    StatusCode::OK,
  ] {
    let mut request = request("POST", "/shards/move", Some("admin"));
    request
      .headers_mut()
      .insert("idempotency-key", "retry-operation".parse()?);
    request
      .headers_mut()
      .insert("x-operation-timestamp", now.to_string().parse()?);
    let response = app.clone().oneshot(request).await?;
    assert_eq!(response.status(), expected);
    identities.push(to_bytes(response.into_body(), 1024).await?);
  }
  assert_eq!(identities[0], identities[1]);
  assert_eq!(identities[1], identities[2]);
  assert_eq!(hits.load(Ordering::SeqCst), 2);
  Ok(())
}

#[tokio::test(start_paused = true)]
async fn slow_request_is_cancelled_with_bounded_wait() -> anyhow::Result<()> {
  let app = Router::new()
    .fallback(any(|| async {
      tokio::time::sleep(std::time::Duration::from_secs(60)).await;
      "late"
    }))
    .layer(middleware::from_fn_with_state(
      security().await?,
      openraft_libp2p_cluster::http::security::guard,
    ));
  let response = app
    .oneshot(request("POST", "/config", Some("admin")))
    .await?;
  assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
  Ok(())
}

#[tokio::test]
async fn audit_records_identity_and_request_id_without_credentials_or_body() -> anyhow::Result<()> {
  use std::{
    io::{self, Write},
    sync::Mutex,
  };

  use tracing::instrument::WithSubscriber;

  #[derive(Clone)]
  struct Capture(Arc<Mutex<Vec<u8>>>);
  impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
      self
        .0
        .lock()
        .map_err(|_| io::Error::other("capture lock"))?
        .extend_from_slice(bytes);
      Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
      Ok(())
    }
  }
  let output = Capture(Arc::new(Mutex::new(Vec::new())));
  let writer = output.clone();
  let subscriber = tracing_subscriber::fmt()
    .without_time()
    .with_ansi(false)
    .with_writer(move || writer.clone())
    .finish();
  let secret = "private-kv-value-and-task-payload";
  let mut request = request("POST", "/write", Some("writer"));
  *request.body_mut() = Body::from(secret);
  let response = app(security().await?)
    .oneshot(request)
    .with_subscriber(subscriber)
    .await?;
  let request_id = response.headers()["x-request-id"].to_str()?;
  let logs = String::from_utf8(output.0.lock().expect("test capture").clone())?;
  assert!(logs.contains(request_id));
  assert!(logs.contains("writer"));
  assert!(!logs.contains(secret));
  assert!(!logs.contains(&token("writer")));
  Ok(())
}

#[tokio::test]
async fn concurrency_budget_rejects_overload_before_accepting_another_handler() -> anyhow::Result<()>
{
  let gate = Arc::new(tokio::sync::Semaphore::new(0));
  let started = Arc::new(AtomicUsize::new(0));
  let counter = started.clone();
  let app = Router::new()
    .fallback(any(move || {
      let gate = gate.clone();
      let counter = counter.clone();
      async move {
        counter.fetch_add(1, Ordering::SeqCst);
        let _permit = gate.acquire().await;
        "done"
      }
    }))
    .layer(middleware::from_fn_with_state(
      security().await?,
      openraft_libp2p_cluster::http::security::guard,
    ));
  let mut requests = Vec::new();
  for index in 1 ..= 128 {
    let mut request = request("GET", "/health", None);
    request
      .extensions_mut()
      .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, index], 45000))));
    requests.push(tokio::spawn(app.clone().oneshot(request)));
  }
  tokio::time::timeout(std::time::Duration::from_secs(5), async {
    while started.load(Ordering::SeqCst) < 128 {
      tokio::task::yield_now().await;
    }
  })
  .await?;
  let response = app.oneshot(request("GET", "/health", None)).await?;
  assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
  for task in requests {
    task.abort();
  }
  Ok(())
}
