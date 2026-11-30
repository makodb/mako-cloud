use std::{path::Path, process::Command};

use mako_storage::{
    CONTROL_MIGRATION_FORMAT_VERSION, ControlMigrationPlan, SequencerKeyKind, StorageErrorKind,
    TenantKeyspace, WriteBatch, WriteOperation, inspect_control_sqlite,
    migrate_control_rocks_to_sqlite, write_control_checkpoint_fence,
};
use tempfile::TempDir;

const DIGEST_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const DIGEST_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DIGEST_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

#[test]
fn operations_cli_accepts_shell_safe_equals_arguments_and_writes_a_bound_plan() {
    let directory = TempDir::new().expect("temporary directory");
    let output = directory.path().join("plan.json");
    let arguments = [
        format!(
            "--source-checkpoint={}",
            directory.path().join("source").display()
        ),
        format!(
            "--temporary-target={}",
            directory.path().join("temporary.sqlite3").display()
        ),
        format!(
            "--final-target={}",
            directory.path().join("live.sqlite3").display()
        ),
        format!(
            "--lock-path={}",
            directory.path().join("migration.lock").display()
        ),
        format!(
            "--receipt={}",
            directory.path().join("receipt.json").display()
        ),
        "--identity=mako-control-cli-test".to_owned(),
        format!("--release-sha256={DIGEST_A}"),
        format!("--configuration-sha256={DIGEST_B}"),
        format!("--source-sha256={DIGEST_C}"),
        format!("--output={}", output.display()),
    ];
    let status = Command::new(env!("CARGO_BIN_EXE_mako-control-storage-ops"))
        .arg("plan-migration")
        .args(arguments)
        .status()
        .expect("run operations CLI");
    assert!(status.success());
    let plan: ControlMigrationPlan =
        serde_json::from_slice(&std::fs::read(output).expect("read plan")).expect("parse plan");
    assert_eq!(plan.database_identity, "mako-control-cli-test");
    assert_eq!(plan.expected_release_sha256, DIGEST_A);
    assert_eq!(plan.expected_configuration_sha256, DIGEST_B);
    assert_eq!(plan.source_checkpoint_sha256, DIGEST_C);
}

#[test]
fn fenced_rocks_checkpoint_migrates_byte_exactly_and_publishes_once() {
    let directory = TempDir::new().expect("temporary directory");
    let source = directory.path().join("source-rocks");
    let rocks = native_source(&source).expect("open source");
    let entries = [
        (
            "control/authentication-identities/v1",
            "dev_01",
            br#"{"passwordHash":"argon2id-preserved","credentialEpoch":7}"#.as_slice(),
        ),
        (
            "control/developer-roles/v1",
            "dev_01",
            br#"{"status":"waitlisted","developerEpoch":3}"#.as_slice(),
        ),
        (
            "control/operator-auth/v1/entitlements",
            "dev_01",
            br#"{"operatorEpoch":4,"permissions":["tenant_read"]}"#.as_slice(),
        ),
        (
            "control/developer-refresh-sessions",
            "session_revoked",
            br#"{"revokedAt":1234}"#.as_slice(),
        ),
        (
            "control/developer-review-decisions",
            "idempotency_01",
            br#"{"outcome":"approved"}"#.as_slice(),
        ),
        (
            "control/developer-mail-outbox",
            "mail_01",
            br#"{"state":"pending"}"#.as_slice(),
        ),
        (
            "control/organizations",
            "org_01",
            br#"{"name":"Migration fixture"}"#.as_slice(),
        ),
        (
            "control/projects",
            "prj_01",
            br#"{"organizationId":"org_01"}"#.as_slice(),
        ),
        (
            "control/environments/prj_01",
            "env_01",
            br#"{"state":"active"}"#.as_slice(),
        ),
        (
            "control/provisioning",
            "workflow_01",
            br#"{"step":"created"}"#.as_slice(),
        ),
        (
            "control/operator-control-center/v1/incidents",
            "incident_01",
            br#"{"status":"open"}"#.as_slice(),
        ),
        (
            "control/operator-control-center/v1/activity",
            "activity_01",
            br#"{"action":"review"}"#.as_slice(),
        ),
        (
            "control/functions/prj_01/env_01",
            "function_01",
            br#"{"activeVersion":"v1"}"#.as_slice(),
        ),
        (
            "control/audit",
            "event_01",
            br#"{"sequence":42}"#.as_slice(),
        ),
    ];
    let mut batch = WriteBatch::new();
    for (domain, item, value) in entries {
        batch.put(
            TenantKeyspace::system_key(domain, item).expect("control key"),
            value,
        );
    }
    let tenant = TenantKeyspace::new("prj_control_fixture", "env_control_fixture")
        .expect("control tenant keyspace");
    let tenant_entries = [
        (
            tenant
                .collection_key("control_collection")
                .expect("collection metadata key"),
            br#"{"schemaVersion":1}"#.as_slice(),
        ),
        (
            tenant
                .internal_rpc_response_key("control-plane", "request_01")
                .expect("internal response key"),
            br#"{"status":"committed"}"#.as_slice(),
        ),
        (
            tenant.sequencer_key(SequencerKeyKind::HighWater),
            b"\0\0\0\0\0\0\0\x2a".as_slice(),
        ),
    ];
    for (key, value) in &tenant_entries {
        batch.put(key, *value);
    }
    native_write(&rocks, batch).expect("seed source");
    drop(rocks);
    write_control_checkpoint_fence(&source, DIGEST_C).expect("fence checkpoint");

    let plan = ControlMigrationPlan {
        format_version: CONTROL_MIGRATION_FORMAT_VERSION,
        source_checkpoint: source,
        temporary_target: directory
            .path()
            .join("migration/control.incomplete.sqlite3"),
        final_target: directory.path().join("live/control.sqlite3"),
        lock_path: directory.path().join("lock/migration.lock"),
        receipt_path: directory.path().join("migration/receipt.json"),
        database_identity: "mako-control-migration-test".into(),
        expected_release_sha256: DIGEST_A.into(),
        expected_configuration_sha256: DIGEST_B.into(),
        source_checkpoint_sha256: DIGEST_C.into(),
    };
    std::fs::create_dir_all(plan.temporary_target.parent().expect("temporary parent"))
        .expect("temporary parent");
    std::fs::create_dir_all(plan.final_target.parent().expect("final parent"))
        .expect("final parent");
    let receipt = migrate_control_rocks_to_sqlite(&plan).expect("migrate");
    assert!(receipt.integrity_verified);
    assert!(receipt.byte_exact_verified);
    assert_eq!(receipt.source, receipt.target);
    assert_eq!(
        receipt.source.record_count,
        (entries.len() + tenant_entries.len()) as u64
    );
    assert!(receipt.source.prefix_counts.len() >= 8);
    assert_eq!(
        receipt.source.prefix_counts.get("tenant:internal-rpc"),
        Some(&1)
    );
    assert!(receipt.control_domain_verified);
    assert!(receipt.adapter_conformance_verified);
    assert!(plan.final_target.is_file());
    assert!(!plan.temporary_target.exists());
    assert_eq!(
        inspect_control_sqlite(&plan.final_target, &plan.database_identity)
            .expect("inspect target"),
        receipt.target
    );
    let repeated =
        migrate_control_rocks_to_sqlite(&plan).expect("matching migration is idempotent");
    assert_eq!(repeated, receipt);
}

#[test]
fn unfenced_or_empty_source_is_never_selected() {
    let directory = TempDir::new().expect("temporary directory");
    let source = directory.path().join("source-rocks");
    drop(native_source(&source).expect("empty source"));
    let plan = ControlMigrationPlan {
        format_version: CONTROL_MIGRATION_FORMAT_VERSION,
        source_checkpoint: source.clone(),
        temporary_target: directory.path().join("temporary.sqlite3"),
        final_target: directory.path().join("live.sqlite3"),
        lock_path: directory.path().join("migration.lock"),
        receipt_path: directory.path().join("receipt.json"),
        database_identity: "mako-control-empty-test".into(),
        expected_release_sha256: DIGEST_A.into(),
        expected_configuration_sha256: DIGEST_B.into(),
        source_checkpoint_sha256: DIGEST_C.into(),
    };
    let error = migrate_control_rocks_to_sqlite(&plan).expect_err("unfenced source");
    assert_eq!(error.kind, StorageErrorKind::Conflict);
    write_control_checkpoint_fence(&source, DIGEST_C).expect("fence empty source");
    let error = migrate_control_rocks_to_sqlite(&plan).expect_err("empty source");
    assert_eq!(error.kind, StorageErrorKind::Corruption);
    assert!(!plan.final_target.exists());
}

#[test]
fn migration_refuses_non_control_keys_incomplete_targets_and_receipt_drift() {
    let directory = TempDir::new().expect("temporary directory");
    let source = directory.path().join("source-rocks");
    let rocks = native_source(&source).expect("open source");
    let mut batch = WriteBatch::new();
    batch.put(b"not-a-control-key", b"must-not-migrate");
    native_write(&rocks, batch).expect("seed invalid source");
    drop(rocks);
    write_control_checkpoint_fence(&source, DIGEST_C).expect("fence checkpoint");
    let mut plan = ControlMigrationPlan {
        format_version: CONTROL_MIGRATION_FORMAT_VERSION,
        source_checkpoint: source,
        temporary_target: directory.path().join("migration/temporary.sqlite3"),
        final_target: directory.path().join("live/control.sqlite3"),
        lock_path: directory.path().join("lock/migration.lock"),
        receipt_path: directory.path().join("migration/receipt.json"),
        database_identity: "mako-control-negative-migration".into(),
        expected_release_sha256: DIGEST_A.into(),
        expected_configuration_sha256: DIGEST_B.into(),
        source_checkpoint_sha256: DIGEST_C.into(),
    };
    let error = migrate_control_rocks_to_sqlite(&plan).expect_err("non-control source key");
    assert_eq!(error.kind, StorageErrorKind::Corruption);
    assert!(!plan.final_target.exists());

    let source = directory.path().join("valid-source-rocks");
    let rocks = native_source(&source).expect("open valid source");
    let mut batch = WriteBatch::new();
    batch.put(
        TenantKeyspace::system_key("control/projects", "prj_01").expect("control key"),
        br#"{"state":"active"}"#,
    );
    native_write(&rocks, batch).expect("seed valid source");
    drop(rocks);
    write_control_checkpoint_fence(&source, DIGEST_C).expect("fence valid checkpoint");
    plan.source_checkpoint = source;
    plan.temporary_target = directory.path().join("migration/temporary-valid.sqlite3");
    plan.lock_path = directory.path().join("lock/migration-valid.lock");
    std::fs::create_dir_all(plan.temporary_target.parent().expect("temporary parent"))
        .expect("temporary parent");
    std::fs::create_dir_all(plan.final_target.parent().expect("final parent"))
        .expect("final parent");
    std::fs::write(&plan.temporary_target, b"interrupted").expect("incomplete target");
    let error = migrate_control_rocks_to_sqlite(&plan).expect_err("incomplete target");
    assert_eq!(error.kind, StorageErrorKind::Conflict);
    std::fs::remove_file(&plan.temporary_target).expect("remove incomplete target");

    migrate_control_rocks_to_sqlite(&plan).expect("complete migration");
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&plan.receipt_path).expect("read receipt"))
            .expect("parse receipt");
    receipt["expected_release_sha256"] = serde_json::Value::String(DIGEST_B.into());
    std::fs::write(
        &plan.receipt_path,
        serde_json::to_vec_pretty(&receipt).expect("encode tampered receipt"),
    )
    .expect("tamper receipt");
    let error = migrate_control_rocks_to_sqlite(&plan).expect_err("receipt drift");
    assert_eq!(error.kind, StorageErrorKind::Conflict);
}

fn native_source(path: &Path) -> Result<rocksdb::DB, rocksdb::Error> {
    let mut options = rocksdb::Options::default();
    options.create_if_missing(true);
    rocksdb::DB::open(&options, path)
}
fn native_write(db: &rocksdb::DB, batch: WriteBatch) -> Result<(), rocksdb::Error> {
    let mut native = rocksdb::WriteBatch::default();
    for operation in batch.operations() {
        match operation {
            WriteOperation::Put { key, value } => native.put(key, value),
            WriteOperation::Delete { key } => native.delete(key),
        }
    }
    let mut options = rocksdb::WriteOptions::default();
    options.set_sync(true);
    db.write_opt(native, &options)
}
