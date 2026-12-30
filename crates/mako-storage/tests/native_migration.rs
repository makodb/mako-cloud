use mako_storage::{
    ProductionVolumeIdentity, RocksDbAdapter, RocksDbConfig, StorageErrorKind, VolumeMarker,
    VolumeState, read_volume_marker,
};
use std::{fs, process::Command};
use tempfile::TempDir;
fn fixture() -> (TempDir, ProductionVolumeIdentity) {
    let root = TempDir::new().unwrap();
    let identity = ProductionVolumeIdentity::new("mako-data-plane", "migration-test").unwrap();
    let mut options = rocksdb::Options::default();
    options.create_if_missing(true);
    let db = rocksdb::DB::open(&options, root.path()).unwrap();
    db.put(b"\0raw\xff", b"original value").unwrap();
    db.put(b"large", vec![7; 1024 * 1024]).unwrap();
    drop(db);
    let marker = VolumeMarker {
        marker_version: 1,
        database_format_version: 1,
        identity: identity.clone(),
        state: VolumeState::Fenced,
    };
    fs::write(
        root.path().join("mako-volume.json"),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
    (root, identity)
}
fn run(path: &std::path::Path, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mako-storage-ops"))
        .arg("migrate-native")
        .arg(format!("--database-path={}", path.display()))
        .args(["--service=mako-data-plane", "--database-id=migration-test"])
        .args(extra)
        .output()
        .unwrap()
}
// A rejected legacy operation must preserve the exact file inventory, including
// hidden files, the old receipt and any interrupted move.
fn inventory(root: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(inventory(&path));
            files.insert(path, Vec::new());
        } else {
            let bytes = fs::read(&path).unwrap();
            files.insert(path, bytes);
        }
    }
    files
}

#[test]
fn local_open_refuses_an_old_bytewise_image_without_creating_a_journal() {
    let root = TempDir::new().unwrap();
    let data = root.path().join("data");
    {
        let db = rocksdb::DB::open_default(&data).unwrap();
        db.put(b"old", b"preserve").unwrap();
    }
    let original = inventory(root.path());
    let error = RocksDbAdapter::open(RocksDbConfig::new(data)).unwrap_err();
    assert!(!error.retryable);
    assert_eq!(error.kind, StorageErrorKind::Unsupported);
    assert!(error.message.contains("format"), "{error}");
    assert_eq!(inventory(root.path()), original);
}

#[test]
fn local_open_rejects_a_journal_from_another_database_before_replay() {
    let root = TempDir::new().unwrap();
    let left = root.path().join("left");
    let right = root.path().join("right");
    for data in [&left, &right] {
        drop(RocksDbAdapter::open(RocksDbConfig::new(data)).unwrap());
    }
    let log = |name: &str| root.path().join(format!("{name}.mako/node/log"));
    fs::rename(log("left"), root.path().join("held")).unwrap();
    fs::rename(log("right"), log("left")).unwrap();
    let original = inventory(root.path());
    let error = RocksDbAdapter::open(RocksDbConfig::new(left)).unwrap_err();
    assert!(!error.retryable);
    assert_eq!(error.kind, StorageErrorKind::Corruption);
    assert!(error.message.contains("journal"), "{error}");
    assert_eq!(inventory(root.path()), original);
}

#[test]
fn legacy_native_volume_is_refused_without_moving_or_rewriting_rows() {
    let (root, _) = fixture();
    let original = inventory(root.path());
    for args in [
        &["--dry-run"][..],
        &[],
        &["--confirm=MIGRATE_NATIVE"],
        &["--confirm=MIGRATE_NATIVE"],
    ] {
        let result = run(root.path(), args);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("unsupported legacy volume format")
        );
        assert_eq!(inventory(root.path()), original);
    }
    let marker = read_volume_marker(root.path()).unwrap();
    assert_eq!(marker.state, VolumeState::Fenced);
    assert_eq!(marker.database_format_version, 1);
    let db =
        rocksdb::DB::open_for_read_only(&rocksdb::Options::default(), root.path(), false).unwrap();
    assert_eq!(
        db.get(b"\0raw\xff").unwrap(),
        Some(b"original value".to_vec())
    );
    assert_eq!(db.get(b"large").unwrap(), Some(vec![7; 1024 * 1024]));
}

#[test]
fn migration_refuses_active_owner_and_unknown_identity() {
    let (root, _) = fixture();
    let db = rocksdb::DB::open(&rocksdb::Options::default(), root.path()).unwrap();
    assert!(
        !run(root.path(), &["--confirm=MIGRATE_NATIVE"])
            .status
            .success()
    );
    assert!(root.path().join("CURRENT").is_file());
    drop(db);
    let mut marker = read_volume_marker(root.path()).unwrap();
    marker.state = VolumeState::Active;
    fs::write(
        root.path().join("mako-volume.json"),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
    assert!(
        !run(root.path(), &["--confirm=MIGRATE_NATIVE"])
            .status
            .success()
    );
    marker.state = VolumeState::Fenced;
    marker.identity.database_id = "another".into();
    fs::write(
        root.path().join("mako-volume.json"),
        serde_json::to_vec(&marker).unwrap(),
    )
    .unwrap();
    assert!(!run(root.path(), &["--dry-run"]).status.success());
}

#[test]
fn interrupted_legacy_move_is_preserved_with_and_without_a_missing_file() {
    let (root, identity) = fixture();
    let db = rocksdb::DB::open(&rocksdb::Options::default(), root.path()).unwrap();
    let mut hash = blake3::Hasher::new();
    hash.update(b"mako-cloud-native-inventory-v1");
    let (mut rows, mut bytes) = (0, 0);
    for row in db.iterator(rocksdb::IteratorMode::Start) {
        let (key, value) = row.unwrap();
        hash.update(&(key.len() as u64).to_be_bytes());
        hash.update(&key);
        hash.update(&(value.len() as u64).to_be_bytes());
        hash.update(&value);
        rows += 1;
        bytes += (key.len() + value.len()) as u64;
    }
    drop(db);
    let files = fs::read_dir(root.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|f| f != "mako-volume.json")
        .collect::<Vec<_>>();
    let journal = serde_json::json!({
        "version": 1, "identity": identity, "files": files,
        "before": { "rows": rows, "bytes": bytes, "blake3": hash.finalize().to_hex().to_string() },
        "after": null,
    });
    fs::write(
        root.path().join("mako-native-migration.json"),
        serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    fs::create_dir(root.path().join("data")).unwrap();
    fs::rename(
        root.path().join(&files[0]),
        root.path().join("data").join(&files[0]),
    )
    .unwrap();
    let withheld = root.path().join(&files[1]);
    let held = fs::read(&withheld).unwrap();
    fs::remove_file(&withheld).unwrap();
    let missing = inventory(root.path());
    assert!(
        !run(root.path(), &["--confirm=MIGRATE_NATIVE"])
            .status
            .success()
    );
    assert_eq!(
        read_volume_marker(root.path())
            .unwrap()
            .database_format_version,
        1
    );
    assert_eq!(inventory(root.path()), missing);
    fs::write(withheld, held).unwrap();
    let complete = inventory(root.path());
    let result = run(root.path(), &["--confirm=MIGRATE_NATIVE"]);
    assert!(!result.status.success());
    assert_eq!(inventory(root.path()), complete);
}
