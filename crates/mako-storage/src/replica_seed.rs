//! Offline conversion from a stopped local Mako volume to a fresh native seed.
//! Never copies or reinterprets the local transaction journal as a Raft journal.
use crate::{
    NativeInventory, ProductionVolumeIdentity, VolumeState, production::write_volume_marker,
    read_volume_marker,
};
use std::{fs, io::Write, path::Path};

pub fn seed_replica_volume(
    source: &Path,
    destination: &Path,
    identity: &ProductionVolumeIdentity,
) -> Result<NativeInventory, String> {
    let safe = |_: &str| {
        "replica seed failed; source remains fenced and destination must not be served".to_owned()
    };
    let marker = read_volume_marker(source).map_err(|_| safe("marker"))?;
    if marker.identity != *identity
        || marker.database_format_version != crate::DATABASE_FORMAT_VERSION
        || marker.state != VolumeState::Fenced
        || !destination.is_absolute()
        || destination.exists()
    {
        return Err("seed requires a matching fenced source and a new absolute destination".into());
    }
    let source_root = fs::canonicalize(source).map_err(|_| safe("source"))?;
    let parent = fs::canonicalize(destination.parent().ok_or_else(|| safe("parent"))?)
        .map_err(|_| safe("parent"))?;
    if parent.starts_with(&source_root) {
        return Err("seed destination cannot be inside the source".into());
    }
    // This acquires the engine writer lock and recovers the local journal.
    // A replicated source is rejected by its persistent log identity.
    let options = mako_rocksdb::Options::default();
    let source_db =
        mako_rocksdb::DB::open(&options, source.join("data")).map_err(|_| safe("source open"))?;
    if source_db
        .replica_status()
        .map_err(|_| safe("source status"))?
        .group_id
        .is_some()
        || !source_db.pending_transactions().is_empty()
    {
        return Err(safe("source unresolved"));
    }
    fs::create_dir(destination).map_err(|_| safe("destination"))?;
    let mut marker = crate::VolumeMarker {
        marker_version: crate::MARKER_VERSION,
        database_format_version: crate::DATABASE_FORMAT_VERSION,
        identity: identity.clone(),
        state: VolumeState::Fenced,
    };
    write_volume_marker(destination, &marker, true).map_err(|_| safe("fence"))?;
    let mut native_options = rocksdb::Options::default();
    native_options.create_if_missing(true);
    let target =
        rocksdb::DB::open(&native_options, destination.join("data")).map_err(|_| safe("target"))?;
    let mut writes = rocksdb::WriteOptions::default();
    writes.set_sync(true);
    let mut batch = rocksdb::WriteBatch::default();
    let mut batch_bytes = 0;
    let mut rows = 0;
    let mut bytes = 0;
    let mut hash = blake3::Hasher::new();
    hash.update(b"mako-cloud-native-inventory-v1");
    for row in source_db.iterator(mako_rocksdb::IteratorMode::Start) {
        let (key, value) = row.map_err(|_| safe("read"))?;
        hash.update(&(key.len() as u64).to_be_bytes());
        hash.update(&key);
        hash.update(&(value.len() as u64).to_be_bytes());
        hash.update(&value);
        rows += 1;
        bytes += (key.len() + value.len()) as u64;
        batch_bytes += key.len() + value.len();
        batch.put(&key, &value);
        if batch.len() >= 256 || batch_bytes >= 16 * 1024 * 1024 {
            target
                .write_opt(std::mem::take(&mut batch), &writes)
                .map_err(|_| safe("write"))?;
            batch_bytes = 0;
        }
    }
    if !batch.is_empty() {
        target
            .write_opt(batch, &writes)
            .map_err(|_| safe("write"))?;
    }
    target.flush().map_err(|_| safe("flush"))?;
    drop(target);
    drop(source_db);
    let receipt = NativeInventory {
        rows,
        bytes,
        blake3: hash.finalize().to_hex().to_string(),
    };
    if crate::native_migration::inventory(&destination.join("data"), false)? != receipt {
        return Err("seed verification differs from source; destination remains fenced".into());
    }
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination.join("replica-seed.json"))
        .map_err(|_| safe("receipt"))?;
    file.write_all(&serde_json::to_vec_pretty(&receipt).map_err(|_| safe("encode"))?)
        .map_err(|_| safe("receipt"))?;
    file.sync_all().map_err(|_| safe("sync"))?;
    marker.state = VolumeState::Provisioned;
    write_volume_marker(destination, &marker, false).map_err(|_| safe("publish"))?;
    Ok(receipt)
}
