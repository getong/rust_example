use std::{
  collections::BTreeSet,
  fs::{self, File, OpenOptions},
  io::{Read, Write},
  path::{Component, Path, PathBuf},
  sync::Arc,
  time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, ensure};
use axum::{
  Extension,
  extract::State,
  http::StatusCode,
  response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
  AppState, Json,
  security::{Principal, Role},
};
use crate::{
  GroupRegistry, NodeId, groups,
  sharding::{ShardTopology, valid_group_id},
  store,
};

const AUDIT_DIR: &str = ".resource-cleanup-audit";
const ARCHIVE_DIR: &str = ".resource-cleanup-archive";
const ENTRY_LIMIT: usize = 100_000;
const AUDIT_LIMIT: u64 = 4 * 1024 * 1024;
const AUDIT_FILE_LIMIT: usize = 10_000;
const ARCHIVE_ATTEMPT_LIMIT: usize = 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum ResourceState {
  Active,
  Migrating,
  Retiring,
  Cleaned,
  Removed,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct DirectoryResource {
  pub path: String,
  pub bytes: u64,
  pub snapshot_files: u64,
  pub files: u64,
  pub modified_unix_ms: u64,
  #[serde(default)]
  pub manifest_digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct GroupResource {
  pub group_id: String,
  pub state: ResourceState,
  pub locally_placed: bool,
  pub registry_open: bool,
  pub permanently_retired: bool,
  pub bytes: u64,
  pub snapshot_files: u64,
  pub archived_bytes: u64,
  pub directories: Vec<DirectoryResource>,
  pub archived_directories: Vec<DirectoryResource>,
  pub archive_eligible: bool,
  pub blockers: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ResourceReport {
  pub node_id: NodeId,
  pub topology_version: u64,
  pub observed_unix_ms: u64,
  pub physical_deletion_supported: bool,
  pub resources: Vec<GroupResource>,
  pub pending_archives: Vec<PendingArchive>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ArchivePath {
  pub source: String,
  pub archive: String,
  pub state: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct PendingArchive {
  pub audit_id: String,
  pub subject: String,
  pub group_id: String,
  pub topology_version: u64,
  pub topology_matches: bool,
  pub paths: Vec<ArchivePath>,
  pub confirmation: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum CleanupRequest {
  DryRun {
    group_id: String,
  },
  Archive {
    group_id: String,
    audit_id: String,
    topology_version: u64,
    confirmation: String,
  },
  Reconcile {
    group_id: String,
    audit_id: String,
    topology_version: u64,
    confirmation: String,
  },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CleanupResponse {
  pub ok: bool,
  pub status: String,
  pub audit_id: String,
  pub dry_run_audit_id: Option<String>,
  pub audit_path: String,
  pub topology_version: u64,
  pub confirmation: Option<String>,
  pub resource: Option<GroupResource>,
  pub archived_paths: Vec<String>,
  pub archived_bytes: u64,
  pub freed_bytes: u64,
  pub error: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct AuditRecord {
  node_id: NodeId,
  subject: String,
  group_id: String,
  created_unix_ms: u64,
  response: CleanupResponse,
}

#[derive(Clone)]
pub struct CleanupService {
  db_dir: PathBuf,
  node_id: NodeId,
  registry: GroupRegistry,
}

impl CleanupService {
  pub fn new(db_dir: PathBuf, node_id: NodeId, registry: GroupRegistry) -> Self {
    Self {
      db_dir,
      node_id,
      registry,
    }
  }

  pub async fn resources(&self) -> anyhow::Result<ResourceReport> {
    let service = self.clone();
    tokio::task::spawn_blocking(move || service.report()).await?
  }

  pub async fn execute(
    &self,
    principal: Principal,
    request: CleanupRequest,
  ) -> anyhow::Result<CleanupResponse> {
    ensure!(principal.role == Role::Admin, "admin role required");
    let service = self.clone();
    let guard = if !matches!(request, CleanupRequest::DryRun { .. }) {
      Some(
        tokio::time::timeout(Duration::from_millis(100), self.registry.lock_resources())
          .await
          .context("resource lifecycle busy; retry cleanup later")?,
      )
    } else {
      None
    };
    tokio::task::spawn_blocking(move || {
      let _guard = guard;
      service.execute_blocking(&principal.subject, request)
    })
    .await?
  }

  fn topology(&self) -> anyhow::Result<Arc<ShardTopology>> {
    self
      .registry
      .shard_topology()
      .context("shard topology unavailable")
  }

  fn report(&self) -> anyhow::Result<ResourceReport> {
    let root = checked_root(&self.db_dir)?;
    let topology = self.topology()?;
    let mut known: BTreeSet<_> = topology
      .groups
      .keys()
      .chain(&topology.retired_groups)
      .cloned()
      .collect();
    for task in topology.migrations.iter().chain(&topology.pending_cleanup) {
      known.extend([task.source_group.clone(), task.target_group.clone()]);
    }
    if let Some(hosted) = self.registry.all() {
      known.extend(hosted.keys().cloned());
    }
    for entry in limited_entries(&root)? {
      let entry_type = entry.file_type()?;
      if (entry_type.is_dir() || entry_type.is_symlink())
        && let Some(group) = entry.file_name().to_str().and_then(directory_group)
      {
        known.insert(group.to_owned());
      }
    }
    let archive = root.join(ARCHIVE_DIR);
    if checked_optional_directory(&archive)? {
      for attempt in limited_entries(&archive)? {
        ensure!(
          uuid::Uuid::parse_str(&attempt.file_name().to_string_lossy()).is_ok(),
          "invalid archive directory"
        );
        checked_optional_directory(&attempt.path())?;
        for entry in limited_entries(&attempt.path())? {
          if let Some(group) = entry.file_name().to_str().and_then(directory_group) {
            known.insert(group.to_owned());
          }
        }
      }
    }
    ensure!(known.len() <= 4096, "too many resource groups");
    let resources = known
      .iter()
      .map(|group| self.group_report(&root, &topology, group))
      .collect::<anyhow::Result<_>>()?;
    Ok(ResourceReport {
      node_id: self.node_id.clone(),
      topology_version: topology.version,
      observed_unix_ms: now_ms(),
      physical_deletion_supported: false,
      resources,
      pending_archives: self.pending_archives(&root, &topology)?,
    })
  }

  fn pending_archives(
    &self,
    root: &Path,
    topology: &ShardTopology,
  ) -> anyhow::Result<Vec<PendingArchive>> {
    let audit = root.join(AUDIT_DIR);
    if !checked_optional_directory(&audit)? {
      return Ok(Vec::new());
    }
    let mut pending = Vec::new();
    for entry in limited_entries(&audit)? {
      let name = entry.file_name();
      let Some(audit_id) = name
        .to_str()
        .and_then(|name| name.strip_suffix(".intent.json"))
      else {
        continue;
      };
      let intent = read_audit(root, audit_id, "intent")?;
      ensure!(
        intent.node_id == self.node_id,
        "archive intent node mismatch"
      );
      let mut finalized = false;
      for status in ["archived", "reconciled"] {
        if audit_record_exists(root, audit_id, status)? {
          match read_audit(root, audit_id, status) {
            Ok(record)
              if record.node_id == intent.node_id
                && record.subject == intent.subject
                && record.group_id == intent.group_id
                && record.response.ok =>
            {
              finalized = true
            }
            _ => {
              tracing::warn!(%audit_id, status, "invalid terminal cleanup audit; retaining pending intent")
            }
          }
        }
      }
      if finalized {
        continue;
      }
      ensure!(
        pending.len() < 64,
        "too many pending archives; reconcile existing intents"
      );
      pending.push(PendingArchive {
        audit_id: audit_id.into(),
        subject: intent.subject.clone(),
        group_id: intent.group_id.clone(),
        topology_version: intent.response.topology_version,
        topology_matches: topology.version == intent.response.topology_version,
        paths: archive_locations(root, &intent)?,
        confirmation: format!(
          "RECONCILE {} {} {} {}",
          self.node_id, intent.group_id, intent.response.topology_version, audit_id
        ),
      });
    }
    pending.sort_by(|left, right| left.audit_id.cmp(&right.audit_id));
    Ok(pending)
  }

  fn reconcile(
    &self,
    root: &Path,
    subject: &str,
    request: &CleanupRequest,
  ) -> anyhow::Result<CleanupResponse> {
    let CleanupRequest::Reconcile {
      group_id: group,
      audit_id,
      topology_version,
      confirmation,
    } = request
    else {
      anyhow::bail!("reconciliation request required");
    };
    let topology_version = *topology_version;
    let topology = self.topology()?;
    ensure!(
      topology.version == topology_version,
      "stale topology version"
    );
    let intent = read_audit(root, audit_id, "intent")?;
    ensure!(
      intent.node_id == self.node_id
        && intent.subject == subject
        && intent.group_id == group.as_str(),
      "archive intent identity mismatch"
    );
    ensure!(
      intent.response.status == "intent" && intent.response.topology_version == topology_version,
      "archive intent version mismatch"
    );
    ensure!(
      confirmation.as_str()
        == format!(
          "RECONCILE {} {} {} {}",
          self.node_id, group, topology_version, audit_id
        ),
      "explicit reconciliation confirmation mismatch"
    );
    let resource = self.group_report(root, &topology, group)?;
    ensure!(
      resource.permanently_retired
        && !resource.registry_open
        && matches!(
          resource.state,
          ResourceState::Cleaned | ResourceState::Removed
        ),
      "group is protected"
    );
    let paths = archive_locations(root, &intent)?;
    ensure!(
      paths
        .iter()
        .all(|path| matches!(path.state.as_str(), "source" | "archived")),
      "archive paths or manifests changed; manual investigation required"
    );
    let planned = intent
      .response
      .resource
      .as_ref()
      .context("archive intent missing resource manifest")?;
    let remaining: BTreeSet<_> = paths
      .iter()
      .filter(|path| path.state == "source")
      .map(|path| path.source.as_str())
      .collect();
    ensure!(
      resource
        .directories
        .iter()
        .map(|directory| directory.path.as_str())
        .collect::<BTreeSet<_>>()
        == remaining,
      "unplanned resource directories appeared"
    );
    if audit_record_exists(root, audit_id, "reconciled")? {
      let previous = read_audit(root, audit_id, "reconciled")?;
      ensure!(
        previous.subject == subject,
        "reconciliation identity mismatch"
      );
      return Ok(previous.response);
    }
    let mut response = intent.response.clone();
    response.ok = true;
    response.status = "reconciled".into();
    response.error = None;
    response.archived_bytes = planned
      .directories
      .iter()
      .zip(&paths)
      .filter(|(_, path)| path.state == "archived")
      .map(|(directory, _)| directory.bytes)
      .sum();
    response.archived_paths = paths
      .into_iter()
      .filter(|path| path.state == "archived")
      .map(|path| root.join(path.archive).to_string_lossy().into_owned())
      .collect();
    response.resource = Some(resource);
    ensure!(
      self.topology()?.version == topology_version,
      "topology changed during reconciliation"
    );
    self.persist(root, subject, group, &mut response)?;
    Ok(response)
  }

  fn group_report(
    &self,
    root: &Path,
    topology: &ShardTopology,
    group: &str,
  ) -> anyhow::Result<GroupResource> {
    ensure!(valid_group_id(group), "invalid group id");
    let registry_open = self.registry.get(group).is_some();
    let globally_active = topology.groups.contains_key(group);
    let locally_placed = topology
      .groups
      .get(group)
      .is_some_and(|spec| spec.replicas.contains_key(&self.node_id));
    let references = |task: &crate::sharding::MigrationTask| {
      task.source_group == group || task.target_group == group || task.collection == group
    };
    let migrating = topology.migrations.iter().any(references);
    let retiring = topology.pending_cleanup.iter().any(references);
    let permanently_retired = topology.retired_groups.contains(group);
    let mut directories = Vec::new();
    for entry in limited_entries(root)? {
      if entry.file_name().to_str().and_then(directory_group) == Some(group) {
        directories.push(directory_usage(root, &entry.path())?);
      }
    }
    let mut archived_directories = Vec::new();
    let archive = root.join(ARCHIVE_DIR);
    if checked_optional_directory(&archive)? {
      for attempt in limited_entries(&archive)? {
        ensure!(
          uuid::Uuid::parse_str(&attempt.file_name().to_string_lossy()).is_ok(),
          "invalid archive directory"
        );
        checked_optional_directory(&attempt.path())?;
        for entry in limited_entries(&attempt.path())? {
          if entry.file_name().to_str().and_then(directory_group) == Some(group) {
            archived_directories.push(directory_usage(root, &entry.path())?);
          }
        }
      }
    }
    directories.sort_by(|left, right| left.path.cmp(&right.path));
    archived_directories.sort_by(|left, right| left.path.cmp(&right.path));
    let mut blockers = Vec::new();
    if globally_active || group == groups::TASKS {
      blockers.push("active_group".into());
    }
    if migrating {
      blockers.push("migration_reference".into());
    }
    if retiring {
      blockers.push("cleanup_reference".into());
    }
    if registry_open {
      blockers.push("registry_open".into());
    }
    if !permanently_retired {
      blockers.push("not_permanently_retired".into());
    }
    if directories.is_empty() {
      blockers.push("no_live_directories".into());
    }
    let state = if migrating {
      ResourceState::Migrating
    } else if retiring {
      ResourceState::Retiring
    } else if globally_active || group == groups::TASKS {
      ResourceState::Active
    } else if registry_open || !permanently_retired {
      ResourceState::Retiring
    } else if directories.is_empty() && archived_directories.is_empty() {
      ResourceState::Removed
    } else {
      ResourceState::Cleaned
    };
    Ok(GroupResource {
      group_id: group.into(),
      state,
      locally_placed,
      registry_open,
      permanently_retired,
      bytes: directories.iter().map(|entry| entry.bytes).sum(),
      snapshot_files: directories.iter().map(|entry| entry.snapshot_files).sum(),
      archived_bytes: archived_directories.iter().map(|entry| entry.bytes).sum(),
      directories,
      archived_directories,
      archive_eligible: blockers.is_empty(),
      blockers,
    })
  }

  fn execute_blocking(
    &self,
    subject: &str,
    request: CleanupRequest,
  ) -> anyhow::Result<CleanupResponse> {
    self.execute_with_rename(subject, request, |source, target| {
      fs::rename(source, target).context("archive directory")
    })
  }

  fn execute_with_rename(
    &self,
    subject: &str,
    request: CleanupRequest,
    mut rename: impl FnMut(&Path, &Path) -> anyhow::Result<()>,
  ) -> anyhow::Result<CleanupResponse> {
    let root = checked_root(&self.db_dir)?;
    if matches!(&request, CleanupRequest::Reconcile { .. }) {
      return self.reconcile(&root, subject, &request);
    }
    let topology = self.topology()?;
    let group = match &request {
      CleanupRequest::DryRun { group_id }
      | CleanupRequest::Archive { group_id, .. }
      | CleanupRequest::Reconcile { group_id, .. } => group_id.clone(),
    };
    ensure!(group.len() <= 256, "group id too long");
    let mut response = CleanupResponse {
      ok: false,
      status: "rejected".into(),
      audit_id: uuid::Uuid::now_v7().to_string(),
      dry_run_audit_id: None,
      audit_path: String::new(),
      topology_version: topology.version,
      confirmation: None,
      resource: None,
      archived_paths: Vec::new(),
      archived_bytes: 0,
      freed_bytes: 0,
      error: None,
    };
    let report = match self.group_report(&root, &topology, &group) {
      Ok(report) => report,
      Err(error) => {
        response.error = Some(error.to_string());
        self.persist(&root, subject, &group, &mut response)?;
        return Ok(response);
      }
    };
    response.resource = Some(report.clone());
    if let CleanupRequest::DryRun { .. } = request {
      response.ok = true;
      response.status = "dry_run".into();
      if report.archive_eligible {
        response.confirmation = Some(format!(
          "ARCHIVE {} {} {} {}",
          self.node_id, group, topology.version, response.audit_id
        ));
      }
      self.persist(&root, subject, &group, &mut response)?;
      return Ok(response);
    }
    let CleanupRequest::Archive {
      audit_id,
      topology_version,
      confirmation,
      ..
    } = request
    else {
      unreachable!()
    };
    response.dry_run_audit_id = Some(audit_id.clone());
    let validation = (|| {
      ensure!(
        report.archive_eligible,
        "group is protected: {}",
        report.blockers.join(", ")
      );
      ensure!(
        topology_version == topology.version,
        "stale topology version"
      );
      let planned = read_plan(&root, &audit_id)?;
      ensure!(
        planned.node_id == self.node_id && planned.subject == subject && planned.group_id == group,
        "dry-run identity mismatch"
      );
      ensure!(
        planned.response.status == "dry_run"
          && planned.response.topology_version == topology_version,
        "dry-run version mismatch"
      );
      ensure!(
        planned.response.confirmation.as_deref() == Some(confirmation.as_str()),
        "explicit archive confirmation mismatch"
      );
      ensure!(
        planned.response.resource.as_ref() == Some(&report),
        "resources changed since dry-run"
      );
      Ok::<_, anyhow::Error>(())
    })();
    if let Err(error) = validation {
      response.error = Some(error.to_string());
      self.persist(&root, subject, &group, &mut response)?;
      return Ok(response);
    }
    response.status = "intent".into();
    self.persist(&root, subject, &group, &mut response)?;
    let operation = (|| {
      let archive_root = create_private_directory(&root, ARCHIVE_DIR)?;
      ensure!(
        limited_entries(&archive_root)?.len() < ARCHIVE_ATTEMPT_LIMIT,
        "archive retention capacity reached; back up and independently retire completed archives"
      );
      let destination = create_private_directory(&archive_root, &response.audit_id)?;
      archive_directories(
        &root,
        &destination,
        &report.directories,
        &mut response,
        |source, target| {
          let latest = self.topology()?;
          ensure!(
            latest.version == topology_version,
            "topology changed during archive"
          );
          let current = self.group_report(&root, &latest, &group)?;
          ensure!(
            current.archive_eligible,
            "group became protected during archive"
          );
          rename(source, target)
        },
      )
    })();
    match operation {
      Ok(()) => {
        response.ok = true;
        response.status = "archived".into();
      }
      Err(error) => {
        response.status = if response.archived_paths.is_empty() {
          "rejected"
        } else {
          "partial_failure"
        }
        .into();
        response.error = Some(error.to_string());
      }
    }
    let latest = self.topology()?;
    response.resource = self.group_report(&root, &latest, &group).ok();
    self.persist(&root, subject, &group, &mut response)?;
    Ok(response)
  }

  fn persist(
    &self,
    root: &Path,
    subject: &str,
    group: &str,
    response: &mut CleanupResponse,
  ) -> anyhow::Result<()> {
    let directory = create_private_directory(root, AUDIT_DIR)?;
    let reserved = if matches!(response.status.as_str(), "dry_run" | "intent") {
      2
    } else {
      0
    };
    ensure!(
      limited_entries(&directory)?.len() < AUDIT_FILE_LIMIT - reserved,
      "audit retention capacity reached; back up and independently retire completed audit sets"
    );
    let path = directory.join(format!("{}.{}.json", response.audit_id, response.status));
    response.audit_path = path.to_string_lossy().into_owned();
    let record = AuditRecord {
      node_id: self.node_id.clone(),
      subject: subject.into(),
      group_id: group.into(),
      created_unix_ms: now_ms(),
      response: response.clone(),
    };
    let bytes = sonic_rs::to_vec(&record)?;
    ensure!(
      bytes.len() as u64 <= AUDIT_LIMIT,
      "audit record exceeds size limit"
    );
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
      use std::os::unix::fs::OpenOptionsExt;
      options.mode(0o600);
    }
    let mut file = options
      .open(&path)
      .context("create persistent cleanup audit")?;
    file
      .write_all(&bytes)
      .context("write persistent cleanup audit")?;
    file.sync_all().context("sync cleanup audit")?;
    File::open(directory)?
      .sync_all()
      .context("sync cleanup audit directory")
  }
}

fn directory_group(name: &str) -> Option<&str> {
  if valid_group_id(name) {
    return Some(name);
  }
  let (group, suffix) = name.split_once(".secondary")?;
  (valid_group_id(group)
    && (suffix.is_empty()
      || suffix
        .strip_prefix('.')
        .is_some_and(|epoch| !epoch.is_empty() && epoch.bytes().all(|byte| byte.is_ascii_digit()))))
  .then_some(group)
}

fn checked_root(path: &Path) -> anyhow::Result<PathBuf> {
  let absolute = if path.is_absolute() {
    path.to_path_buf()
  } else {
    std::env::current_dir()?.join(path)
  };
  let mut checked = PathBuf::new();
  for component in absolute.components() {
    ensure!(
      !matches!(component, Component::ParentDir),
      "parent traversal forbidden"
    );
    checked.push(component);
    let metadata = fs::symlink_metadata(&checked).context("inspect resource root")?;
    ensure!(
      !metadata.file_type().is_symlink(),
      "symlink in resource root"
    );
    ensure!(
      metadata.is_dir(),
      "resource root component is not a directory"
    );
  }
  Ok(checked)
}

fn checked_optional_directory(path: &Path) -> anyhow::Result<bool> {
  match fs::symlink_metadata(path) {
    Ok(metadata) => {
      ensure!(
        !metadata.file_type().is_symlink(),
        "symlink rejected: {}",
        path.display()
      );
      ensure!(metadata.is_dir(), "expected directory: {}", path.display());
      Ok(true)
    }
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
    Err(error) => Err(error.into()),
  }
}

fn create_private_directory(parent: &Path, name: &str) -> anyhow::Result<PathBuf> {
  checked_root(parent)?;
  let path = parent.join(name);
  let mut builder = fs::DirBuilder::new();
  #[cfg(unix)]
  {
    use std::os::unix::fs::DirBuilderExt;
    builder.mode(0o700);
  }
  match builder.create(&path) {
    Ok(()) => File::open(parent)?.sync_all()?,
    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
    Err(error) => return Err(error.into()),
  }
  ensure!(checked_optional_directory(&path)?, "directory disappeared");
  Ok(path)
}

fn limited_entries(path: &Path) -> anyhow::Result<Vec<fs::DirEntry>> {
  let entries: Vec<_> = fs::read_dir(path)?
    .take(ENTRY_LIMIT + 1)
    .collect::<Result<_, _>>()?;
  ensure!(
    entries.len() <= ENTRY_LIMIT,
    "resource entry limit exceeded"
  );
  Ok(entries)
}

fn directory_usage(root: &Path, path: &Path) -> anyhow::Result<DirectoryResource> {
  ensure!(
    checked_optional_directory(path)?,
    "resource directory disappeared"
  );
  let mut report = DirectoryResource {
    path: path
      .strip_prefix(root)?
      .to_str()
      .context("non-UTF8 directory")?
      .into(),
    bytes: 0,
    files: 0,
    snapshot_files: 0,
    modified_unix_ms: 0,
    manifest_digest: String::new(),
  };
  let mut manifest = std::collections::BTreeMap::new();
  let mut pending = vec![(path.to_path_buf(), 0usize)];
  let mut visited = 0usize;
  while let Some((entry, depth)) = pending.pop() {
    visited += 1;
    ensure!(
      visited <= ENTRY_LIMIT && depth <= 64,
      "resource scan limit exceeded"
    );
    let metadata = fs::symlink_metadata(&entry)?;
    ensure!(
      !metadata.file_type().is_symlink(),
      "symlink rejected: {}",
      entry.display()
    );
    let relative = entry
      .strip_prefix(path)?
      .to_str()
      .context("non-UTF8 manifest path")?
      .to_owned();
    let modified = metadata.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
    manifest.insert(
      relative,
      (
        metadata.is_dir(),
        if metadata.is_file() {
          metadata.len()
        } else {
          0
        },
        modified,
      ),
    );
    report.modified_unix_ms = report.modified_unix_ms.max(
      metadata
        .modified()?
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?,
    );
    if metadata.is_dir() {
      for child in limited_entries(&entry)? {
        ensure!(
          pending.len() + visited < ENTRY_LIMIT,
          "resource scan limit exceeded"
        );
        pending.push((child.path(), depth + 1));
      }
    } else {
      ensure!(
        metadata.is_file(),
        "special file rejected: {}",
        entry.display()
      );
      report.bytes = report
        .bytes
        .checked_add(metadata.len())
        .context("resource size overflow")?;
      report.files += 1;
      if entry
        .strip_prefix(path)?
        .components()
        .any(|component| component.as_os_str() == "snapshots")
      {
        report.snapshot_files += 1;
      }
    }
  }
  let digest = Sha256::digest(sonic_rs::to_vec(&manifest)?);
  report.manifest_digest = digest.iter().map(|byte| format!("{byte:02x}")).collect();
  Ok(report)
}

fn read_plan(root: &Path, audit_id: &str) -> anyhow::Result<AuditRecord> {
  read_audit(root, audit_id, "dry_run")
}

fn audit_record_exists(root: &Path, audit_id: &str, status: &str) -> anyhow::Result<bool> {
  let parsed = uuid::Uuid::parse_str(audit_id).context("invalid audit id")?;
  ensure!(parsed.to_string() == audit_id, "noncanonical audit id");
  match fs::symlink_metadata(
    root
      .join(AUDIT_DIR)
      .join(format!("{audit_id}.{status}.json")),
  ) {
    Ok(metadata) => {
      ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "invalid audit file"
      );
      Ok(true)
    }
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
    Err(error) => Err(error.into()),
  }
}

fn archive_locations(root: &Path, intent: &AuditRecord) -> anyhow::Result<Vec<ArchivePath>> {
  let planned = intent
    .response
    .resource
    .as_ref()
    .context("archive intent missing resource manifest")?;
  let archive = root.join(ARCHIVE_DIR);
  let destination = archive.join(&intent.response.audit_id);
  if checked_optional_directory(&archive)? {
    checked_optional_directory(&destination)?;
  }
  planned
    .directories
    .iter()
    .map(|directory| {
      ensure!(
        directory_group(&directory.path) == Some(intent.group_id.as_str()),
        "invalid intent directory"
      );
      let source = root.join(&directory.path);
      let target = destination.join(&directory.path);
      let source_exists = checked_optional_directory(&source)?;
      let target_exists = checked_optional_directory(&target)?;
      let state = match (source_exists, target_exists) {
        (true, true) => "both",
        (false, false) => "missing",
        (present, _) => {
          let mut actual = directory_usage(root, if present { &source } else { &target })?;
          actual.path = directory.path.clone();
          if actual != *directory {
            "changed"
          } else if present {
            "source"
          } else {
            "archived"
          }
        }
      };
      Ok(ArchivePath {
        source: directory.path.clone(),
        archive: target.strip_prefix(root)?.to_string_lossy().into_owned(),
        state: state.into(),
      })
    })
    .collect()
}

fn read_audit(root: &Path, audit_id: &str, status: &str) -> anyhow::Result<AuditRecord> {
  let parsed = uuid::Uuid::parse_str(audit_id).context("invalid audit id")?;
  ensure!(parsed.to_string() == audit_id, "noncanonical audit id");
  let audit = root.join(AUDIT_DIR);
  ensure!(checked_optional_directory(&audit)?, "dry-run audit missing");
  let path = audit.join(format!("{audit_id}.{status}.json"));
  let metadata = fs::symlink_metadata(&path).context("dry-run audit missing")?;
  ensure!(
    metadata.is_file() && !metadata.file_type().is_symlink(),
    "invalid dry-run audit file"
  );
  let mut bytes = Vec::new();
  File::open(path)?
    .take(AUDIT_LIMIT + 1)
    .read_to_end(&mut bytes)?;
  ensure!(
    bytes.len() as u64 <= AUDIT_LIMIT,
    "dry-run audit exceeds size limit"
  );
  let plan: AuditRecord = sonic_rs::from_slice(&bytes)?;
  ensure!(
    plan.response.audit_id == audit_id,
    "dry-run audit id mismatch"
  );
  ensure!(plan.response.status == status, "audit status mismatch");
  Ok(plan)
}

fn archive_directories(
  root: &Path,
  destination: &Path,
  planned: &[DirectoryResource],
  response: &mut CleanupResponse,
  mut rename: impl FnMut(&Path, &Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
  for directory in planned {
    ensure!(
      directory_group(&directory.path).is_some(),
      "invalid planned directory"
    );
    let source = if valid_group_id(&directory.path) {
      store::group_db_dir(root, &directory.path)
    } else {
      root.join(&directory.path)
    };
    ensure!(
      directory_usage(root, &source)? == *directory,
      "directory changed before archive"
    );
    checked_root(destination)?;
    let target = destination.join(&directory.path);
    ensure!(
      fs::symlink_metadata(&target)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
      "archive destination exists"
    );
    rename(&source, &target)?;
    response
      .archived_paths
      .push(target.to_string_lossy().into_owned());
    response.archived_bytes += directory.bytes;
    File::open(root)?.sync_all()?;
    File::open(destination)?.sync_all()?;
  }
  Ok(())
}

fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_millis()
    .try_into()
    .unwrap_or(u64::MAX)
}

fn admin(principal: Option<Extension<Principal>>) -> Result<Principal, Response> {
  match principal {
    Some(Extension(principal)) if principal.role == Role::Admin => Ok(principal),
    _ => Err(
      (
        StatusCode::FORBIDDEN,
        Json(sonic_rs::json!({"ok": false, "error": "admin role required"})),
      )
        .into_response(),
    ),
  }
}

async fn service(state: &AppState) -> Result<CleanupService, Response> {
  let topology = tokio::time::timeout(
    Duration::from_secs(5),
    crate::sharding::admin::call_group_admin::<ShardTopology>(
      &state.registry,
      &state.network,
      groups::TASKS,
      "get_topology",
      &sonic_rs::json!({}),
    ),
  )
  .await;
  match topology {
    Ok(Ok(topology)) => state.registry.set_shard_topology(topology),
    _ => return Err(failure("fresh topology unavailable")),
  }
  Ok(CleanupService::new(
    state.db_dir.clone(),
    state.node_id.clone(),
    state.registry.clone(),
  ))
}

fn failure(error: impl std::fmt::Display) -> Response {
  (
    StatusCode::SERVICE_UNAVAILABLE,
    Json(sonic_rs::json!({"ok": false, "error": error.to_string()})),
  )
    .into_response()
}

pub async fn get_resources(
  State(state): State<Arc<AppState>>,
  principal: Option<Extension<Principal>>,
) -> Response {
  if let Err(response) = admin(principal) {
    return response;
  }
  let service = match service(&state).await {
    Ok(service) => service,
    Err(response) => return response,
  };
  match service.resources().await {
    Ok(report) => Json(report).into_response(),
    Err(error) => failure(error),
  }
}

pub async fn post_cleanup(
  State(state): State<Arc<AppState>>,
  principal: Option<Extension<Principal>>,
  Json(request): Json<CleanupRequest>,
) -> Response {
  let principal = match admin(principal) {
    Ok(principal) => principal,
    Err(response) => return response,
  };
  let service = match service(&state).await {
    Ok(service) => service,
    Err(response) => return response,
  };
  match service.execute(principal, request).await {
    Ok(response) => (
      if response.ok {
        StatusCode::OK
      } else {
        StatusCode::CONFLICT
      },
      Json(response),
    )
      .into_response(),
    Err(error) => failure(error),
  }
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;

  use super::*;

  #[tokio::test]
  async fn partial_archive_keeps_completed_paths_and_persistent_failure_audit() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let node = NodeId::new("local");
    let layout = crate::sharding::ShardLayout {
      groups: BTreeMap::new(),
    };
    let registry = GroupRegistry::with_layout(layout.clone());
    let mut topology = ShardTopology::from_layout(&layout);
    topology.version = 3;
    topology.retired_groups.insert("old".into());
    registry.set_shard_topology(topology.clone());
    for name in ["old", "old.secondary", "old.secondary.1"] {
      fs::create_dir(root.join(name)).unwrap();
      fs::write(root.join(name).join("data"), b"retained").unwrap();
    }
    let service = CleanupService::new(root.clone(), node, registry.clone());
    let plan = service
      .execute(
        Principal {
          subject: "operator".into(),
          role: Role::Admin,
        },
        CleanupRequest::DryRun {
          group_id: "old".into(),
        },
      )
      .await
      .unwrap();
    let _guard = registry.lock_resources().await;
    let mut calls = 0;
    let result = service
      .execute_with_rename(
        "operator",
        CleanupRequest::Archive {
          group_id: "old".into(),
          audit_id: plan.audit_id,
          topology_version: 3,
          confirmation: plan.confirmation.unwrap(),
        },
        |source, target| {
          calls += 1;
          if calls == 2 {
            anyhow::bail!("injected rename failure");
          }
          fs::rename(source, target)?;
          Ok(())
        },
      )
      .unwrap();
    assert!(!result.ok);
    assert_eq!(result.status, "partial_failure");
    assert_eq!(result.archived_bytes, 8);
    assert_eq!(result.freed_bytes, 0);
    assert_eq!(result.archived_paths.len(), 1);
    assert_eq!(
      fs::read(Path::new(&result.archived_paths[0]).join("data")).unwrap(),
      b"retained"
    );
    assert_eq!(
      fs::read(root.join("old.secondary/data")).unwrap(),
      b"retained"
    );
    assert_eq!(
      fs::read(root.join("old.secondary.1/data")).unwrap(),
      b"retained"
    );
    assert_eq!(registry.shard_topology().unwrap().as_ref(), &topology);
    let persisted: AuditRecord =
      sonic_rs::from_slice(&fs::read(&result.audit_path).unwrap()).unwrap();
    assert_eq!(persisted.response.status, "partial_failure");
    assert_eq!(persisted.response.archived_paths, result.archived_paths);
    fs::remove_file(&result.audit_path).unwrap();
    let incomplete_final = root
      .join(AUDIT_DIR)
      .join(format!("{}.archived.json", result.audit_id));
    fs::write(&incomplete_final, b"{").unwrap();
    let service = CleanupService::new(root.clone(), NodeId::new("local"), registry.clone());
    let report = service.resources().await.unwrap();
    let old = report
      .resources
      .iter()
      .find(|resource| resource.group_id == "old")
      .unwrap();
    assert_eq!(old.bytes, 16);
    assert_eq!(old.archived_bytes, 8);
    assert_eq!(old.state, ResourceState::Cleaned);
    drop(_guard);
    assert_eq!(report.pending_archives.len(), 1);
    fs::remove_file(incomplete_final).unwrap();
    let pending = &report.pending_archives[0];
    assert_eq!(pending.audit_id, result.audit_id);
    assert_eq!(
      pending
        .paths
        .iter()
        .filter(|path| path.state == "archived")
        .count(),
      1
    );
    assert_eq!(
      pending
        .paths
        .iter()
        .filter(|path| path.state == "source")
        .count(),
      2
    );
    let reconcile = CleanupRequest::Reconcile {
      group_id: "old".into(),
      audit_id: pending.audit_id.clone(),
      topology_version: 3,
      confirmation: pending.confirmation.clone(),
    };
    let wrong_subject = Principal {
      subject: "someone-else".into(),
      role: Role::Admin,
    };
    assert!(
      service
        .execute(wrong_subject, reconcile.clone())
        .await
        .is_err()
    );
    let principal = Principal {
      subject: "operator".into(),
      role: Role::Admin,
    };
    let mut stale_request = reconcile.clone();
    if let CleanupRequest::Reconcile {
      topology_version, ..
    } = &mut stale_request
    {
      *topology_version = 4;
    }
    assert!(
      service
        .execute(principal.clone(), stale_request)
        .await
        .is_err()
    );
    let remaining_directory = root.join("old.secondary");
    let original_modified = fs::metadata(&remaining_directory)
      .unwrap()
      .modified()
      .unwrap();
    let unplanned_file = remaining_directory.join("unplanned");
    fs::write(&unplanned_file, b"unexpected").unwrap();
    assert!(
      service
        .execute(principal.clone(), reconcile.clone())
        .await
        .is_err()
    );
    fs::remove_file(unplanned_file).unwrap();
    File::open(&remaining_directory)
      .unwrap()
      .set_times(fs::FileTimes::new().set_modified(original_modified))
      .unwrap();
    let reconciled = service
      .execute(principal.clone(), reconcile.clone())
      .await
      .unwrap();
    assert_eq!(reconciled.status, "reconciled");
    assert_eq!(reconciled.archived_bytes, 8);
    assert_eq!(reconciled.freed_bytes, 0);
    assert!(
      service
        .resources()
        .await
        .unwrap()
        .pending_archives
        .is_empty()
    );
    assert_eq!(
      service
        .execute(principal, reconcile)
        .await
        .unwrap()
        .audit_path,
      reconciled.audit_path
    );
    let retry = service
      .execute(
        Principal {
          subject: "operator".into(),
          role: Role::Admin,
        },
        CleanupRequest::DryRun {
          group_id: "old".into(),
        },
      )
      .await
      .unwrap();
    let completed = service
      .execute(
        Principal {
          subject: "operator".into(),
          role: Role::Admin,
        },
        CleanupRequest::Archive {
          group_id: "old".into(),
          audit_id: retry.audit_id,
          topology_version: 3,
          confirmation: retry.confirmation.unwrap(),
        },
      )
      .await
      .unwrap();
    assert!(completed.ok);
    assert_eq!(completed.archived_bytes, 16);
    assert_eq!(completed.resource.unwrap().archived_bytes, 24);
  }

  #[test]
  fn only_admin_extension_passes_handler_guard() {
    assert!(admin(None).is_err());
    for role in [Role::Reader, Role::Writer, Role::Tasks, Role::Recovery] {
      assert!(
        admin(Some(Extension(Principal {
          subject: "operator".into(),
          role
        })))
        .is_err()
      );
    }
    assert!(
      admin(Some(Extension(Principal {
        subject: "operator".into(),
        role: Role::Admin
      })))
      .is_ok()
    );
  }
}
