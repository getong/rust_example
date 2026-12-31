use std::{collections::BTreeMap, fs, path::Path};

use openraft::BasicNode;
use openraft_libp2p_cluster::{
  GroupRegistry, NodeId,
  http::{
    cleanup::{CleanupRequest, CleanupResponse, CleanupService, ResourceState},
    security::{Principal, Role},
  },
  sharding::{ShardLayout, ShardTopology},
};
use tempfile::TempDir;

fn fixture() -> (TempDir, GroupRegistry, CleanupService) {
  let directory = tempfile::tempdir().unwrap();
  let root = directory.path().canonicalize().unwrap();
  let node = NodeId::new("local");
  let replicas = BTreeMap::from([(
    node.clone(),
    BasicNode {
      addr: "local".into(),
    },
  )]);
  let layout = ShardLayout {
    groups: BTreeMap::from([
      ("tasks".into(), replicas.clone()),
      ("users".into(), replicas),
    ]),
  };
  let registry = GroupRegistry::with_layout(layout.clone());
  let mut topology = ShardTopology::from_layout(&layout);
  topology.version = 7;
  topology.retired_groups.insert("retired".into());
  registry.set_shard_topology(topology);
  fs::create_dir(root.join("retired")).unwrap();
  fs::write(root.join("retired/CURRENT"), b"manifest").unwrap();
  fs::create_dir(root.join("retired/snapshots")).unwrap();
  fs::write(root.join("retired/snapshots/epoch_1"), b"snapshot").unwrap();
  fs::create_dir(root.join("retired.secondary")).unwrap();
  fs::write(root.join("retired.secondary/cache"), b"secondary").unwrap();
  fs::create_dir(root.join("retired.secondary.2")).unwrap();
  fs::write(root.join("retired.secondary.2/cache"), b"cache").unwrap();
  let service = CleanupService::new(root, node, registry.clone());
  (directory, registry, service)
}

fn admin() -> Principal {
  Principal {
    subject: "operator".into(),
    role: Role::Admin,
  }
}

async fn dry_run(service: &CleanupService) -> CleanupResponse {
  service
    .execute(
      admin(),
      CleanupRequest::DryRun {
        group_id: "retired".into(),
      },
    )
    .await
    .unwrap()
}

fn archive(plan: &CleanupResponse) -> CleanupRequest {
  CleanupRequest::Archive {
    group_id: "retired".into(),
    audit_id: plan.audit_id.clone(),
    topology_version: plan.topology_version,
    confirmation: plan.confirmation.clone().unwrap(),
  }
}

fn read_audit(path: &str) -> CleanupResponse {
  #[derive(serde::Deserialize)]
  struct Record {
    response: CleanupResponse,
  }
  sonic_rs::from_slice::<Record>(&fs::read(path).unwrap())
    .unwrap()
    .response
}

#[tokio::test]
async fn dry_run_reports_primary_secondary_snapshots_and_durable_audit_without_mutation() {
  let (directory, registry, service) = fixture();
  let topology = registry.shard_topology().unwrap();
  let plan = dry_run(&service).await;
  assert!(plan.ok);
  assert_eq!(plan.status, "dry_run");
  assert_eq!(plan.topology_version, 7);
  assert!(
    plan
      .confirmation
      .as_deref()
      .unwrap()
      .starts_with("ARCHIVE local retired 7 ")
  );
  let resource = plan.resource.as_ref().unwrap();
  assert_eq!(resource.bytes, 30);
  assert_eq!(resource.snapshot_files, 1);
  assert_eq!(resource.directories.len(), 3);
  assert!(resource.archive_eligible);
  assert_eq!(resource.state, ResourceState::Cleaned);
  assert!(directory.path().join("retired/CURRENT").exists());
  assert_eq!(registry.shard_topology().unwrap(), topology);
  assert_eq!(read_audit(&plan.audit_path).audit_id, plan.audit_id);
}

#[tokio::test]
async fn explicit_archive_preserves_all_bytes_and_reports_retained_archive_after_restart() {
  let (directory, registry, service) = fixture();
  let topology = registry.shard_topology().unwrap();
  let plan = dry_run(&service).await;
  let result = service.execute(admin(), archive(&plan)).await.unwrap();
  assert!(result.ok, "{:?}", result.error);
  assert_eq!(result.status, "archived");
  assert_eq!(result.archived_bytes, 30);
  assert_eq!(result.freed_bytes, 0);
  assert_eq!(result.archived_paths.len(), 3);
  assert!(!directory.path().join("retired").exists());
  assert!(!directory.path().join("retired.secondary").exists());
  assert!(!directory.path().join("retired.secondary.2").exists());
  let archive_root = directory
    .path()
    .join(".resource-cleanup-archive")
    .join(&result.audit_id);
  assert_eq!(
    fs::read(archive_root.join("retired/CURRENT")).unwrap(),
    b"manifest"
  );
  assert_eq!(
    fs::read(archive_root.join("retired.secondary/cache")).unwrap(),
    b"secondary"
  );
  assert!(read_audit(&result.audit_path).ok);
  assert!(Path::new(&result.audit_path.replace(".archived.json", ".intent.json")).is_file());
  let restarted = CleanupService::new(
    directory.path().canonicalize().unwrap(),
    NodeId::new("local"),
    registry.clone(),
  );
  let report = restarted.resources().await.unwrap();
  let retired = report
    .resources
    .iter()
    .find(|entry| entry.group_id == "retired")
    .unwrap();
  assert_eq!(retired.state, ResourceState::Cleaned);
  assert_eq!(retired.archived_bytes, 30);
  assert_eq!(retired.bytes, 0);
  assert!(!retired.archive_eligible);
  assert!(!report.physical_deletion_supported);
  assert_eq!(registry.shard_topology().unwrap(), topology);
  let replay = restarted.execute(admin(), archive(&plan)).await.unwrap();
  assert!(!replay.ok);
  assert_eq!(replay.archived_bytes, 0);
}

#[tokio::test]
async fn missing_confirmation_stale_version_changed_resources_and_wrong_subject_are_rejected() {
  let (directory, registry, service) = fixture();
  let plan = dry_run(&service).await;
  let mut request = archive(&plan);
  if let CleanupRequest::Archive { confirmation, .. } = &mut request {
    confirmation.clear();
  }
  let rejected = service.execute(admin(), request).await.unwrap();
  assert!(!rejected.ok);
  assert!(rejected.error.unwrap().contains("confirmation"));
  let mut other = admin();
  other.subject = "other".into();
  let rejected = service.execute(other, archive(&plan)).await.unwrap();
  assert!(rejected.error.unwrap().contains("identity"));
  fs::write(directory.path().join("retired/extra"), b"changed").unwrap();
  let rejected = service.execute(admin(), archive(&plan)).await.unwrap();
  assert!(rejected.error.unwrap().contains("changed"));
  let mut topology = (*registry.shard_topology().unwrap()).clone();
  topology.version += 1;
  registry.set_shard_topology(topology);
  let rejected = service.execute(admin(), archive(&plan)).await.unwrap();
  assert!(rejected.error.unwrap().contains("stale"));
  assert!(directory.path().join("retired/CURRENT").exists());
  assert!(Path::new(&rejected.audit_path).is_file());
}

#[tokio::test]
async fn still_active_group_on_another_node_and_unknown_group_are_protected() {
  let (directory, registry, service) = fixture();
  let mut topology = (*registry.shard_topology().unwrap()).clone();
  let mut active = topology.groups["users"].clone();
  active.replicas = BTreeMap::from([(
    NodeId::new("remote"),
    BasicNode {
      addr: "remote".into(),
    },
  )]);
  topology.groups.insert("retired".into(), active);
  registry.set_shard_topology(topology);
  let plan = dry_run(&service).await;
  assert_eq!(plan.resource.as_ref().unwrap().state, ResourceState::Active);
  assert!(!plan.resource.as_ref().unwrap().archive_eligible);
  let rejected = service
    .execute(
      admin(),
      CleanupRequest::Archive {
        group_id: "retired".into(),
        audit_id: plan.audit_id,
        topology_version: 7,
        confirmation: "ARCHIVE".into(),
      },
    )
    .await
    .unwrap();
  assert!(!rejected.ok);
  assert!(rejected.error.unwrap().contains("active_group"));
  fs::create_dir(directory.path().join("unknown")).unwrap();
  let unknown = service
    .execute(
      admin(),
      CleanupRequest::DryRun {
        group_id: "unknown".into(),
      },
    )
    .await
    .unwrap();
  assert!(!unknown.resource.unwrap().archive_eligible);
}

#[tokio::test]
async fn migration_and_pending_cleanup_references_protect_even_retired_groups() {
  let (directory, registry, service) = fixture();
  let original = (*registry.shard_topology().unwrap()).clone();
  let task: openraft_libp2p_cluster::sharding::MigrationTask = sonic_rs::from_str(
    r#"{"id":"migration","kind":{"kind":"merge"},"source_group":"retired","target_group":"users","collection":"users","start":null,"end":null,"target_replicas":{}}"#,
  ).unwrap();
  for pending in [false, true] {
    let mut topology = original.clone();
    if pending {
      topology.pending_cleanup.push(task.clone());
    } else {
      topology.migrations.push(task.clone());
    }
    registry.set_shard_topology(topology);
    let plan = dry_run(&service).await;
    let resource = plan.resource.unwrap();
    assert!(!resource.archive_eligible);
    assert_eq!(
      resource.state,
      if pending {
        ResourceState::Retiring
      } else {
        ResourceState::Migrating
      }
    );
    let rejected = service
      .execute(
        admin(),
        CleanupRequest::Archive {
          group_id: "retired".into(),
          audit_id: plan.audit_id,
          topology_version: plan.topology_version,
          confirmation: "ARCHIVE".into(),
        },
      )
      .await
      .unwrap();
    assert!(!rejected.ok);
    assert!(rejected.error.unwrap().contains(if pending {
      "cleanup_reference"
    } else {
      "migration_reference"
    }));
    assert!(directory.path().join("retired/CURRENT").exists());
  }
}

#[tokio::test]
async fn fence_is_shared_and_latest_topology_is_checked_after_waiting() {
  let (directory, registry, service) = fixture();
  let plan = dry_run(&service).await;
  let guard = registry.lock_resources().await;
  let task = tokio::spawn({
    let service = service.clone();
    let request = archive(&plan);
    async move { service.execute(admin(), request).await }
  });
  tokio::task::yield_now().await;
  let mut topology = (*registry.shard_topology().unwrap()).clone();
  topology.version += 1;
  registry.set_shard_topology(topology);
  drop(guard);
  let rejected = task.await.unwrap().unwrap();
  assert!(rejected.error.unwrap().contains("stale"));
  assert!(directory.path().join("retired").exists());
}

#[tokio::test]
async fn rejects_non_admin_recovery_unknown_delete_and_path_traversal() {
  let (directory, _, service) = fixture();
  for role in [Role::Reader, Role::Writer, Role::Tasks, Role::Recovery] {
    let principal = Principal {
      subject: "other".into(),
      role,
    };
    assert!(
      service
        .execute(
          principal,
          CleanupRequest::DryRun {
            group_id: "retired".into()
          }
        )
        .await
        .is_err()
    );
  }
  assert!(
    sonic_rs::from_str::<CleanupRequest>(r#"{"action":"delete","group_id":"retired"}"#).is_err()
  );
  for group in [
    "../retired",
    "/retired",
    "retired.secondary",
    "..",
    "retired/../users",
  ] {
    let rejected = service
      .execute(
        admin(),
        CleanupRequest::DryRun {
          group_id: group.into(),
        },
      )
      .await
      .unwrap();
    assert!(!rejected.ok);
    assert!(rejected.error.unwrap().contains("invalid group"));
  }
  assert!(directory.path().join("retired").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_primary_secondary_nested_audit_and_root_symlinks() {
  use std::os::unix::fs::symlink;
  for relative in [
    "retired/nested",
    "retired.secondary/link",
    "retired.secondary.2/link",
  ] {
    let (directory, _, service) = fixture();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("precious"), b"untouched").unwrap();
    symlink(outside.path(), directory.path().join(relative)).unwrap();
    let rejected = dry_run(&service).await;
    assert!(!rejected.ok);
    assert!(rejected.error.unwrap().contains("symlink"));
    assert_eq!(
      fs::read(outside.path().join("precious")).unwrap(),
      b"untouched"
    );
  }
  for relative in ["retired", "retired.secondary", "retired.secondary.2"] {
    let (directory, _, service) = fixture();
    let outside = tempfile::tempdir().unwrap();
    fs::rename(
      directory.path().join(relative),
      outside.path().join("saved"),
    )
    .unwrap();
    symlink(
      outside.path().join("saved"),
      directory.path().join(relative),
    )
    .unwrap();
    let rejected = dry_run(&service).await;
    assert!(!rejected.ok);
    assert!(rejected.error.unwrap().contains("symlink"));
    assert!(outside.path().join("saved").is_dir());
  }
  let (directory, registry, service) = fixture();
  let outside = tempfile::tempdir().unwrap();
  symlink(
    outside.path(),
    directory.path().join(".resource-cleanup-audit"),
  )
  .unwrap();
  assert!(
    service
      .execute(
        admin(),
        CleanupRequest::DryRun {
          group_id: "retired".into()
        }
      )
      .await
      .is_err()
  );
  assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
  let links = tempfile::tempdir().unwrap();
  symlink(directory.path(), links.path().join("root")).unwrap();
  let linked_service = CleanupService::new(
    links.path().canonicalize().unwrap().join("root"),
    NodeId::new("local"),
    registry,
  );
  assert!(linked_service.resources().await.is_err());
}
