//! Semantic ordered key-value storage boundary and adapters.
//!
//! Production exposes no remote connector or backend-selection surface:
//!
//! ```compile_fail
//! use mako_storage::{AdapterConnectionConfig, DistributedAdapter};
//! ```

#![forbid(unsafe_code)]

mod conformance;
mod contract;
mod control_migration;
mod error;
mod key_codec;
mod memory;
mod native_migration;
mod replica_seed;
pub use replica_seed::seed_replica_volume;
mod production;
mod readiness;
mod rocks;
mod sqlite;

pub use contract::{
    AdapterCapabilities, AtomicWrite, Capability, CompareAndWriteResult, ConditionalPut,
    Durability, HealthReport, HealthStatus, KeyCondition, KeyRange, KeyValue, KvAdapter,
    KvSnapshot, KvTransaction, ScanDirection, ScanRequest, SnapshotId, TransactionMode, WriteBatch,
    WriteOperation,
};
pub use control_migration::{
    CONTROL_MIGRATION_FORMAT_VERSION, ControlMigrationPlan, ControlMigrationReceipt, KvInventory,
    inspect_control_rocks_checkpoint, inspect_control_sqlite, migrate_control_rocks_to_sqlite,
    write_control_checkpoint_fence, write_control_migration_receipt,
};
pub use error::{StorageError, StorageErrorKind, StorageResult};
pub use key_codec::{
    DecodedChangeKey, DecodedIndexKey, DecodedRevisionKey, KeyCodecError, SequencerKeyKind,
    TenantKeyspace,
};
pub use memory::{FailurePoint, MemoryAdapter};
pub use native_migration::{
    NativeInventory, NativeMigration, inspect_native_migration, migrate_native_volume,
};
pub use production::{
    DATABASE_FORMAT_VERSION, MARKER_FILE_NAME, MARKER_VERSION, ProductionRocksDb,
    ProductionRocksDbConfig, ProductionStorageHealth, ProductionVolumeIdentity,
    SequencerRecoveryReport, TenantRecoveryEvidence, VolumeMarker, VolumeState,
    activate_fenced_volume, fence_production_volume, provision_production_volume,
    read_volume_marker,
};
pub use readiness::{ReadinessFailure, ReadinessStatus, StorageReadiness, check_storage_readiness};
pub use rocks::{
    ROCKSDB_CORRUPTION_DIAGNOSTIC, RocksDbAdapter, RocksDbConfig, RocksDbHealthSignals,
    replica_admin_request,
};
pub use sqlite::{CONTROL_SQLITE_FORMAT_VERSION, SqliteAdapter, SqliteConfig, SqliteHealthSignals};

/// Identifies this workspace component in diagnostics.
pub const COMPONENT: &str = "storage";
pub use conformance::{
    ConformanceCheck, ConformanceFactory, ConformanceOutcome, ConformanceReport,
    run_adapter_conformance,
};
