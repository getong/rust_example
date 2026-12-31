use std::{
  collections::{HashMap, HashSet},
  net::SocketAddr,
  path::{Path, PathBuf},
  sync::{Arc, Mutex},
  time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, ensure};
use axum::{
  body::{Body, Bytes, to_bytes},
  extract::{ConnectInfo, Request, State},
  http::{HeaderMap, HeaderValue, Method, StatusCode, header::AUTHORIZATION},
  middleware::Next,
  response::{IntoResponse, Response},
};
use clap::Args;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::Instrument;

const MAX_TRACKED_CLIENTS: usize = 10_000;
const MAX_IDEMPOTENCY_RECORDS: usize = 256;
const OPERATION_WINDOW_SECS: u64 = 300;

#[derive(Args, Debug, Clone, Default)]
pub struct HttpOptions {
  #[arg(
    long,
    help = "JSON credentials file; each entry has subject, role, token, expires_unix_secs"
  )]
  pub http_auth_file: Option<PathBuf>,
  #[arg(long, requires = "http_tls_key")]
  pub http_tls_cert: Option<PathBuf>,
  #[arg(long, requires = "http_tls_cert")]
  pub http_tls_key: Option<PathBuf>,
  #[arg(
    long,
    help = "Explicitly permit authenticated plaintext HTTP behind a trusted TLS proxy"
  )]
  pub http_allow_plaintext: bool,
  #[arg(
    long,
    help = "Explicitly allow broad secret-file permissions or a foreign Unix owner"
  )]
  pub http_allow_insecure_secret_permissions: bool,
  #[arg(
    long,
    help = "Allow unauthenticated HTTP on loopback for local development only"
  )]
  pub http_insecure_development: bool,
  #[arg(
    long,
    help = "Allow recovery credentials to request a WAL durability downgrade"
  )]
  pub allow_durability_downgrade: bool,
}

impl HttpOptions {
  pub fn validate(&self, addr: SocketAddr) -> anyhow::Result<()> {
    ensure!(
      self.http_tls_cert.is_some() == self.http_tls_key.is_some(),
      "HTTP TLS requires both certificate and key"
    );
    ensure!(
      !self.http_insecure_development || addr.ip().is_loopback(),
      "unauthenticated development HTTP must bind a loopback address"
    );
    ensure!(
      self.http_auth_file.is_some() || self.http_insecure_development,
      "HTTP requires --http-auth-file (or loopback-only --http-insecure-development)"
    );
    ensure!(
      addr.ip().is_loopback() || self.http_tls_cert.is_some() || self.http_allow_plaintext,
      "non-loopback HTTP requires TLS or explicit --http-allow-plaintext behind a trusted TLS \
       proxy"
    );
    Ok(())
  }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
  Reader,
  Writer,
  Tasks,
  Admin,
  Recovery,
}

#[derive(Debug, Clone)]
pub struct Principal {
  pub subject: String,
  pub role: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
  subject: String,
  role: Role,
  token: String,
  expires_unix_secs: u64,
}

struct Identity {
  principal: Principal,
  digest: [u8; 32],
  expires: u64,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
enum Category {
  Read,
  Write,
  Tasks,
  Admin,
  Probe,
}

impl Category {
  fn budget(self) -> u32 {
    match self {
      Self::Read => 120,
      Self::Write => 60,
      Self::Tasks => 30,
      Self::Admin => 10,
      Self::Probe => 60,
    }
  }
}

fn policy(method: &Method, path: &str) -> (Category, Role) {
  match (method, path) {
    (&Method::GET, "/health") => (Category::Read, Role::Reader),
    (&Method::POST, "/read" | "/cache/read" | "/scan") => (Category::Read, Role::Writer),
    (&Method::POST, "/write" | "/update" | "/delete" | "/cache/write") => {
      (Category::Write, Role::Writer)
    }
    (
      &Method::GET,
      "/graph" | "/graph.dot" | "/graph.svg" | "/cluster" | "/cluster/openraft" | "/cluster/libp2p",
    ) => (Category::Probe, Role::Reader),
    (
      &Method::GET,
      "/rocksdb/entries" | "/sqlite/values" | "/metrics" | "/openraft/nodes" | "/libp2p/nodes"
      | "/libp2p/info" | "/groups",
    ) => (Category::Read, Role::Reader),
    (&Method::GET, "/metadata") => (Category::Read, Role::Reader),
    (&Method::GET, route) if route.starts_with("/metadata/") => (Category::Read, Role::Reader),
    (_, route) if route == "/tasks" || route.starts_with("/tasks/") => {
      (Category::Tasks, Role::Tasks)
    }
    _ => (Category::Admin, Role::Admin),
  }
}

fn permits(actual: Role, required: Role, path: &str) -> bool {
  matches!(actual, Role::Admin | Role::Recovery)
    || actual == required
    || (actual == Role::Reader && matches!(path, "/read" | "/cache/read" | "/scan"))
    || (actual == Role::Writer
      && (path == "/metadata" || path.starts_with("/metadata/"))
      && required == Role::Reader)
}

struct Bucket {
  start: Instant,
  count: u32,
}

struct Operation {
  started: Instant,
  fingerprint: [u8; 32],
  response: Option<(StatusCode, HeaderMap, Bytes)>,
}

pub struct HttpSecurity {
  pub options: HttpOptions,
  pub node_id: String,
  identities: Vec<Identity>,
  clients: Mutex<HashMap<(String, Category), Bucket>>,
  operations: Mutex<HashMap<(String, String), Operation>>,
  requests: Arc<Semaphore>,
  pub probes: Arc<Semaphore>,
  pub renders: Arc<Semaphore>,
}

impl HttpSecurity {
  pub async fn load(options: HttpOptions, addr: SocketAddr) -> anyhow::Result<Self> {
    options.validate(addr)?;
    if options.http_allow_insecure_secret_permissions {
      tracing::warn!("HTTP secret-file owner/permission checks explicitly disabled");
    }
    let credentials = if let Some(file) = &options.http_auth_file {
      let bytes = read_secret_file(file, options.http_allow_insecure_secret_permissions).await?;
      sonic_rs::from_slice::<Vec<Credential>>(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid HTTP credentials file"))?
    } else {
      Vec::new()
    };
    Self::from_credentials(options, credentials)
  }

  fn from_credentials(options: HttpOptions, credentials: Vec<Credential>) -> anyhow::Result<Self> {
    ensure!(
      options.http_insecure_development || !credentials.is_empty(),
      "HTTP credentials must not be empty"
    );
    ensure!(credentials.len() <= 256, "too many HTTP credentials");
    let mut subjects = HashSet::new();
    let mut digests = HashSet::new();
    let mut identities = Vec::with_capacity(credentials.len());
    for credential in credentials {
      ensure!(
        !credential.subject.is_empty()
          && credential.subject.len() <= 64
          && credential
            .subject
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)),
        "invalid credential subject"
      );
      ensure!(
        credential.token.len() >= 32
          && credential.token.len() <= 256
          && credential.token.bytes().all(|byte| byte.is_ascii_graphic()),
        "HTTP tokens must have 32..256 visible ASCII bytes"
      );
      ensure!(
        credential.expires_unix_secs > unix_secs(),
        "HTTP credential has expired"
      );
      let digest = Sha256::digest(credential.token.as_bytes()).into();
      ensure!(
        subjects.insert(credential.subject.clone()) && digests.insert(digest),
        "duplicate HTTP credential subject or token"
      );
      identities.push(Identity {
        principal: Principal {
          subject: credential.subject,
          role: credential.role,
        },
        digest,
        expires: credential.expires_unix_secs,
      });
    }
    Ok(Self {
      options,
      node_id: String::new(),
      identities,
      clients: Mutex::new(HashMap::new()),
      operations: Mutex::new(HashMap::new()),
      requests: Arc::new(Semaphore::new(128)),
      probes: Arc::new(Semaphore::new(16)),
      renders: Arc::new(Semaphore::new(2)),
    })
  }

  fn authenticate(&self, headers: &HeaderMap) -> Option<Principal> {
    if self.options.http_insecure_development && self.identities.is_empty() {
      return Some(Principal {
        subject: "local-development".into(),
        role: Role::Admin,
      });
    }
    if headers.get_all(AUTHORIZATION).iter().count() != 1 {
      return None;
    }
    let header = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = header.strip_prefix("Bearer ")?;
    if !(32 ..= 256).contains(&token.len()) {
      return None;
    }
    let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    self
      .identities
      .iter()
      .find(|identity| bool::from(identity.digest.ct_eq(&digest)) && identity.expires > unix_secs())
      .map(|identity| identity.principal.clone())
  }

  fn allow(&self, identity: String, category: Category) -> bool {
    if self.options.http_insecure_development && self.identities.is_empty() {
      return true;
    }
    let Ok(mut buckets) = self.clients.lock() else {
      return false;
    };
    let key = (identity, category);
    if !buckets.contains_key(&key) && buckets.len() >= MAX_TRACKED_CLIENTS {
      buckets.retain(|_, bucket| bucket.start.elapsed() < Duration::from_secs(60));
      if buckets.len() >= MAX_TRACKED_CLIENTS {
        return false;
      }
    }
    let bucket = buckets.entry(key).or_insert_with(|| Bucket {
      start: Instant::now(),
      count: 0,
    });
    if bucket.start.elapsed() >= Duration::from_secs(60) {
      bucket.start = Instant::now();
      bucket.count = 0;
    }
    if bucket.count >= category.budget() {
      return false;
    }
    bucket.count += 1;
    true
  }

  pub async fn acquire_probe(&self) -> Result<OwnedSemaphorePermit, String> {
    tokio::time::timeout(Duration::from_secs(2), self.probes.clone().acquire_owned())
      .await
      .map_err(|_| "HTTP query fan-out budget exhausted".to_string())?
      .map_err(|_| "HTTP query fan-out budget closed".to_string())
  }
}

pub(super) async fn read_secret_file(path: &Path, allow_insecure: bool) -> anyhow::Result<Vec<u8>> {
  let path = path.to_owned();
  tokio::task::spawn_blocking(move || {
    use std::io::Read;

    #[cfg(unix)]
    let file = {
      use std::os::unix::fs::MetadataExt;

      use rustix::fs::{Mode, OFlags, open};

      let descriptor = open(
        &path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
      )
      .context("open HTTP secret file without following symlinks")?;
      let file = std::fs::File::from(descriptor);
      let metadata = file.metadata().context("inspect HTTP secret file")?;
      ensure!(metadata.is_file(), "HTTP secret must be a regular file");
      ensure!(
        allow_insecure || metadata.mode() & 0o077 == 0,
        "HTTP secret file must deny all group/other permissions (use chmod 600)"
      );
      ensure!(
        allow_insecure || metadata.uid() == rustix::process::geteuid().as_raw(),
        "HTTP secret file must be owned by the effective user"
      );
      file
    };
    #[cfg(not(unix))]
    let file = {
      let _ = allow_insecure;
      let metadata = std::fs::symlink_metadata(&path)?;
      ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "HTTP secret must be a regular non-symlink file"
      );
      std::fs::File::open(&path).context("open HTTP secret file")?
    };
    let mut bytes = Vec::new();
    file
      .take(1024 * 1024 + 1)
      .read_to_end(&mut bytes)
      .context("read HTTP secret file")?;
    ensure!(bytes.len() <= 1024 * 1024, "HTTP secret file exceeds 1 MiB");
    Ok(bytes)
  })
  .await
  .context("join HTTP secret-file reader")?
}

pub(super) fn migration_operation_id(subject: &str, key: &str) -> String {
  let digest = Sha256::digest(format!("{subject}\0{key}").as_bytes());
  digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unix_secs() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map_or(0, |time| time.as_secs())
}

fn rejected(status: StatusCode, reason: &'static str) -> Response {
  metrics::counter!("http_reject_total", "status" => status.as_str().to_owned()).increment(1);
  if status == StatusCode::TOO_MANY_REQUESTS {
    metrics::counter!("http_429_total").increment(1);
  }
  if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
    metrics::counter!("authorization_reject_total").increment(1);
  }
  let mut response = (status, reason).into_response();
  if status == StatusCode::TOO_MANY_REQUESTS {
    response
      .headers_mut()
      .insert("retry-after", HeaderValue::from_static("60"));
  }
  if status == StatusCode::UNAUTHORIZED {
    response
      .headers_mut()
      .insert("www-authenticate", HeaderValue::from_static("Bearer"));
  }
  response
}

pub async fn guard(
  State(security): State<Arc<HttpSecurity>>,
  mut request: Request,
  next: Next,
) -> Response {
  let request_id = uuid::Uuid::now_v7().to_string();
  let started = Instant::now();
  let source = request
    .extensions()
    .get::<ConnectInfo<SocketAddr>>()
    .map(|address| address.0.ip());
  let operation = request
    .extensions()
    .get::<axum::extract::MatchedPath>()
    .map_or("unmatched", |path| path.as_str())
    .to_owned();
  let span = tracing::info_span!("http_request", %request_id, node_id = %security.node_id, operation = %operation);
  let response = tokio::time::timeout(Duration::from_secs(30), async {
    let Some(source) = source else { return rejected(StatusCode::SERVICE_UNAVAILABLE, "missing transport identity"); };
    let Ok(_permit) = security.requests.clone().try_acquire_owned() else { return rejected(StatusCode::SERVICE_UNAVAILABLE, "HTTP concurrency budget exhausted"); };
    let path = request.uri().path().to_owned();
    let (category, required) = policy(request.method(), &path);
    if !security.allow(format!("ip:{source}"), category) { return rejected(StatusCode::TOO_MANY_REQUESTS, "client rate limit exceeded"); }
    if path == "/health" && request.method() == Method::GET { return next.run(request).await; }
    let Some(principal) = security.authenticate(request.headers()) else {
      tracing::warn!(%source, reason = "authentication", "HTTP request rejected");
      return rejected(StatusCode::UNAUTHORIZED, "valid Bearer credentials required");
    };
    if !permits(principal.role, required, &path) {
      tracing::warn!(%source, subject = %principal.subject, role = ?principal.role, reason = "authorization", "HTTP request rejected");
      return rejected(StatusCode::FORBIDDEN, "role does not permit this operation");
    }
    if !security.allow(format!("subject:{}", principal.subject), category) { return rejected(StatusCode::TOO_MANY_REQUESTS, "subject rate limit exceeded"); }
    metrics::counter!("authenticated_total").increment(1);
    tracing::info!(%source, subject = %principal.subject, role = ?principal.role, "HTTP request authorized");
    request.extensions_mut().insert(principal.clone());
    request.extensions_mut().insert(RequestId(request_id.clone()));
    let mut operation_key = None;
    if request.method() == Method::POST && matches!(path.as_str(), "/shards/split" | "/shards/move" | "/shards/merge") {
      let Some(key) = request.headers().get("idempotency-key").and_then(|value| value.to_str().ok()).filter(|key| !key.is_empty() && key.len() <= 128 && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))).map(str::to_owned) else { return rejected(StatusCode::BAD_REQUEST, "a valid Idempotency-Key is required"); };
      let Some(timestamp) = request.headers().get("x-operation-timestamp").and_then(|value| value.to_str().ok()).and_then(|value| value.parse::<u64>().ok()) else { return rejected(StatusCode::BAD_REQUEST, "X-Operation-Timestamp (Unix seconds) is required"); };
      let now = unix_secs();
      if timestamp > now.saturating_add(30) || now.saturating_sub(timestamp) > OPERATION_WINDOW_SECS { return rejected(StatusCode::BAD_REQUEST, "operation timestamp is outside the allowed window"); }
      let (parts, body) = request.into_parts();
      let bytes = match to_bytes(body, 256 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return rejected(StatusCode::PAYLOAD_TOO_LARGE, "request body exceeds limit"),
      };
      let fingerprint = Sha256::digest([path.as_bytes(), b"\0", bytes.as_ref()].concat()).into();
      let record_key = (principal.subject.clone(), key);
      {
        let Ok(mut operations) = security.operations.lock() else { return rejected(StatusCode::SERVICE_UNAVAILABLE, "operation registry unavailable"); };
        operations.retain(|_, operation| operation.started.elapsed() < Duration::from_secs(OPERATION_WINDOW_SECS + 60));
        if let Some(existing) = operations.get(&record_key) {
          if existing.fingerprint != fingerprint { return rejected(StatusCode::CONFLICT, "idempotency key belongs to a different request"); }
          if let Some((status, headers, body)) = &existing.response {
            let mut response = (*status, body.clone()).into_response();
            *response.headers_mut() = headers.clone();
            return response;
          }
          return rejected(StatusCode::CONFLICT, "operation already submitted; inspect topology before retrying");
        }
        if operations.len() >= MAX_IDEMPOTENCY_RECORDS { return rejected(StatusCode::SERVICE_UNAVAILABLE, "operation registry is full"); }
        operations.insert(record_key.clone(), Operation { started: Instant::now(), fingerprint, response: None });
      }
      operation_key = Some(record_key);
      request = Request::from_parts(parts, Body::from(bytes));
      let operation_id = migration_operation_id(&principal.subject, operation_key.as_ref().map(|(_, key)| key.as_str()).unwrap_or_default());
      tracing::info!(%operation_id, "migration operation submitted");
      request.extensions_mut().insert(MigrationOperation(operation_id));
    }
    let mut response = match tokio::time::timeout(Duration::from_secs(30), next.run(request)).await {
      Ok(response) => response,
      Err(_) => return rejected(StatusCode::GATEWAY_TIMEOUT, "HTTP operation timed out; its commit outcome may be unknown"),
    };
    if let Some(key) = operation_key {
      let (parts, body) = response.into_parts();
      let bytes = match to_bytes(body, 256 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return rejected(StatusCode::INTERNAL_SERVER_ERROR, "operation response exceeds limit; inspect topology"),
      };
      if let Ok(mut operations) = security.operations.lock() {
        if parts.status.is_success() {
          if let Some(operation) = operations.get_mut(&key) {
            operation.response = Some((parts.status, parts.headers.clone(), bytes.clone()));
          }
        } else {
          operations.remove(&key);
        }
      }
      response = Response::from_parts(parts, Body::from(bytes));
    }
    response
  }.instrument(span)).await.unwrap_or_else(|_| rejected(StatusCode::GATEWAY_TIMEOUT, "HTTP request timed out; inspect operation status before retrying"));
  let status = response.status();
  metrics::histogram!("http_request_duration_seconds").record(started.elapsed().as_secs_f64());
  tracing::info!(%request_id, %operation, status = status.as_u16(), elapsed_ms = started.elapsed().as_millis() as u64, "HTTP request completed");
  let mut response = response;
  if let Ok(value) = HeaderValue::from_str(&request_id) {
    response.headers_mut().insert("x-request-id", value);
  }
  response
}

#[derive(Debug, Clone)]
pub struct RequestId(pub String);

#[derive(Debug, Clone)]
pub struct MigrationOperation(pub String);

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn migration_operation_identity_is_stable_and_subject_scoped() {
    let operation = migration_operation_id("operator", "retry-key");
    assert_eq!(operation.len(), 64);
    assert_eq!(operation, migration_operation_id("operator", "retry-key"));
    assert_ne!(operation, migration_operation_id("another", "retry-key"));
    assert_ne!(operation, migration_operation_id("operator", "another-key"));
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn private_key_reader_rejects_public_permissions_and_nonregular_files() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let key = directory.path().join("server.key");
    std::fs::write(&key, b"private key fixture").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(read_secret_file(&key, false).await.is_err());
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
      read_secret_file(&key, false).await.unwrap(),
      b"private key fixture"
    );
    assert!(read_secret_file(directory.path(), true).await.is_err());
  }
}
