use mako_storage::{ProductionVolumeIdentity, VolumeMarker, VolumeState, read_volume_marker};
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
#[test]
fn migration_preserves_binary_rows_and_restarts_without_copying() {
    let (root, _) = fixture();
    assert!(run(root.path(), &["--dry-run"]).status.success());
    assert!(!run(root.path(), &[]).status.success());
    for _ in 0..2 {
        let result = run(root.path(), &["--confirm=MIGRATE_NATIVE"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(receipt["before"], receipt["after"]);
        assert_eq!(receipt["after"]["rows"], 2);
    }
    let marker = read_volume_marker(root.path()).unwrap();
    assert_eq!(marker.state, VolumeState::Fenced);
    assert_eq!(marker.database_format_version, 2);
    assert!(root.path().join("data/CURRENT").is_file());
    assert!(root.path().join("data.mako/node/log/FORMAT").is_file());
    let db = mako_storage::RocksDbAdapter::open(mako_storage::RocksDbConfig::new(
        root.path().join("data"),
    ))
    .unwrap();
    use mako_storage::KvAdapter;
    assert_eq!(
        futures::executor::block_on(db.get(b"\0raw\xff")).unwrap(),
        Some(b"original value".to_vec())
    );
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
fn migration_resumes_an_interrupted_move_and_rejects_a_missing_file() {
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
    let journal = mako_storage::NativeMigration {
        version: 1,
        identity,
        files: files.clone(),
        before: mako_storage::NativeInventory {
            rows,
            bytes,
            blake3: hash.finalize().to_hex().to_string(),
        },
        after: None,
    };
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
    fs::write(withheld, held).unwrap();
    let result = run(root.path(), &["--confirm=MIGRATE_NATIVE"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
