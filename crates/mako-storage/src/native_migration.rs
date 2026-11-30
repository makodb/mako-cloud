//! Offline format-1 adoption. The journal makes file moves restartable; rows
//! remain in the same native RocksDB files, with no checkpoint or backup copy.
use std::{fs, io::Write, path::Path};

use crate::{
    ProductionVolumeIdentity, VolumeState, production::write_volume_marker, read_volume_marker,
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};

const JOURNAL: &str = "mako-native-migration.json";
const LOCK: &str = ".mako-native-migration.lock";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NativeInventory {
    pub rows: u64,
    pub bytes: u64,
    pub blake3: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeMigration {
    pub version: u32,
    pub identity: ProductionVolumeIdentity,
    pub files: Vec<String>,
    pub before: NativeInventory,
    pub after: Option<NativeInventory>,
}
fn safe<T>(r: Result<T, impl std::fmt::Display>) -> Result<T, String> {
    r.map_err(|_| "native migration I/O failed; volume remains fenced".into())
}
pub(crate) fn inventory(path: &Path, adopted: bool) -> Result<NativeInventory, String> {
    let options = rocksdb::Options::default();
    let families = safe(rocksdb::DB::list_cf(&options, path))?;
    if !adopted && families != ["default"] {
        return Err("legacy volume must contain only the default column family".into());
    }
    // A writable native handle takes the RocksDB writer lock. The stopped owner
    // cannot still hold it, including during initial journal creation.
    let db = safe(rocksdb::DB::open_cf(&options, path, families))?;
    let mut hash = blake3::Hasher::new();
    hash.update(b"mako-cloud-native-inventory-v1");
    let mut rows = 0;
    let mut bytes = 0;
    for row in db.iterator(rocksdb::IteratorMode::Start) {
        let (key, value) = safe(row)?;
        if key.len() > mako_rocksdb::MAX_KEY_BYTES || value.len() > 16 * 1024 * 1024 {
            return Err("native row exceeds supported key or value limit".into());
        }
        hash.update(&(key.len() as u64).to_be_bytes());
        hash.update(&key);
        hash.update(&(value.len() as u64).to_be_bytes());
        hash.update(&value);
        rows += 1;
        bytes += (key.len() + value.len()) as u64;
    }
    Ok(NativeInventory {
        rows,
        bytes,
        blake3: hash.finalize().to_hex().to_string(),
    })
}
fn sync(path: &Path) -> Result<(), String> {
    safe(safe(fs::File::open(path))?.sync_all())
}
fn save(root: &Path, journal: &NativeMigration) -> Result<(), String> {
    let tmp = root.join(format!("{JOURNAL}.tmp"));
    let mut file = safe(
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp),
    )?;
    safe(file.write_all(&safe(serde_json::to_vec_pretty(journal))?))?;
    safe(file.sync_all())?;
    safe(fs::rename(tmp, root.join(JOURNAL)))?;
    sync(root)
}
fn load(root: &Path, identity: &ProductionVolumeIdentity) -> Result<NativeMigration, String> {
    let journal: NativeMigration =
        safe(serde_json::from_slice(&safe(fs::read(root.join(JOURNAL)))?))?;
    if journal.version != 1
        || &journal.identity != identity
        || journal.files.is_empty()
        || journal
            .files
            .iter()
            .any(|f| f.is_empty() || f.contains('/') || f == "." || f == "..")
    {
        return Err("invalid native migration journal".into());
    }
    Ok(journal)
}
/// Inspect without creating files. Execution requires an explicitly fenced
/// legacy marker and the exclusive release-operation maintenance window.
pub fn inspect_native_migration(
    root: &Path,
    identity: &ProductionVolumeIdentity,
) -> Result<(), String> {
    if !root.is_absolute() || safe(root.symlink_metadata())?.file_type().is_symlink() {
        return Err("native migration requires a real absolute volume directory".into());
    }
    let marker = read_volume_marker(root).map_err(|_| "invalid volume marker")?;
    if marker.marker_version != 1
        || marker.database_format_version != 1
        || &marker.identity != identity
    {
        return Err("native migration requires a matching format-1 volume".into());
    }
    if root.join(JOURNAL).exists() {
        load(root, identity)?;
    } else if !root.join("CURRENT").is_file()
        || root.join("data").exists()
        || root.join("data.mako").exists()
    {
        return Err("legacy native volume is incomplete or has an unexpected destination".into());
    }
    Ok(())
}
pub fn migrate_native_volume(
    root: &Path,
    identity: &ProductionVolumeIdentity,
) -> Result<NativeMigration, String> {
    let marker = read_volume_marker(root).map_err(|_| "invalid volume marker")?;
    if marker.database_format_version == 2
        && marker.identity == *identity
        && marker.state == VolumeState::Fenced
    {
        let journal = load(root, identity)?;
        if journal.after.as_ref() == Some(&journal.before) {
            return Ok(journal);
        }
        return Err("format-2 migration receipt is incomplete".into());
    }
    inspect_native_migration(root, identity)?;
    if marker.state != VolumeState::Fenced {
        return Err("stop and fence the volume before migration".into());
    }
    let lock = safe(
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(LOCK)),
    )?;
    safe(lock.try_lock_exclusive())?;
    let mut journal = if root.join(JOURNAL).exists() {
        load(root, identity)?
    } else {
        let before = inventory(root, false)?;
        let mut files = Vec::new();
        for entry in safe(fs::read_dir(root))? {
            let entry = safe(entry)?;
            let name = safe(entry.file_name().into_string().map_err(|_| "filename"))?;
            if [crate::MARKER_FILE_NAME, LOCK].contains(&name.as_str()) {
                continue;
            }
            if !safe(entry.file_type())?.is_file() {
                return Err("unexpected directory or symlink in legacy volume".into());
            }
            files.push(name);
        }
        files.sort();
        let j = NativeMigration {
            version: 1,
            identity: identity.clone(),
            files,
            before,
            after: None,
        };
        save(root, &j)?;
        j
    };
    if journal.after.is_none() {
        let data = root.join("data");
        // Once native adoption begins, Mako owns restartable generation moves.
        if !root.join("data.mako").exists() {
            if !data.exists() {
                safe(fs::create_dir(&data))?;
                sync(root)?;
            }
            for name in &journal.files {
                let source = root.join(name);
                let target = data.join(name);
                match (source.exists(), target.exists()) {
                    (true, false) => {
                        safe(fs::rename(source, target))?;
                        sync(&data)?;
                        sync(root)?;
                    }
                    (false, true) => (),
                    _ => {
                        return Err(
                            "migration file is missing or duplicated; refusing to proceed".into(),
                        );
                    }
                }
            }
        }
        let mut options = mako_rocksdb::Options::default();
        options.create_if_missing(true);
        options.set_max_transactions(4);
        // Open the engine directly: Cloud accounting recovery intentionally
        // changes derived rows and belongs after byte-exact migration checks.
        let engine = mako_rocksdb::OptimisticTransactionDB::open(&options, &data)
            .map_err(|_| "native adoption failed; retry while fenced")?;
        drop(engine);
        let after = inventory(&data, true)?;
        if after != journal.before {
            return Err("native migration changed user rows; volume remains fenced".into());
        }
        journal.after = Some(after);
        save(root, &journal)?;
    }
    let mut marker = marker;
    marker.database_format_version = 2;
    write_volume_marker(root, &marker, false)
        .map_err(|_| "cannot publish migrated volume marker")?;
    Ok(journal)
}
