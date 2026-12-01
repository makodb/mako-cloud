mod accounting;
mod replica_admin;
mod replication;
pub use replica_admin::replica_admin_request;

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use futures::channel::oneshot;
use mako_rocksdb::{
    DBRawIteratorWithThreadMode, Error as RocksError, ErrorKind as RocksErrorKind,
    OptimisticTransactionDB, OptimisticTransactionOptions, Options, Outcome, ReadOptions,
    SnapshotWithThreadMode, WriteBatch as EngineBatch, WriteOptions,
};

use crate::{
    AdapterCapabilities, AtomicWrite, Capability, CompareAndWriteResult, Durability, HealthReport,
    HealthStatus, KeyCondition, KeyRange, KeyValue, KvAdapter, KvSnapshot, KvTransaction,
    ScanDirection, ScanRequest, SnapshotId, StorageError, StorageErrorKind, StorageResult,
    TransactionMode, WriteBatch, WriteOperation,
};

const DEFAULT_MAXIMUM_BATCH_OPERATIONS: usize = 10_000;
const DEFAULT_MAXIMUM_SCAN_ITEMS: usize = 10_000;

/// What the adapter reports from the moment RocksDB signals corruption until
/// the process is restarted. It names the recovery procedure because nothing
/// the service can do by itself is safe: the volume has to be preserved and
/// judged by an operator.
pub const ROCKSDB_CORRUPTION_DIAGNOSTIC: &str = "storage_corruption_detected:mutations_refused:see=docs/dev-book.md#runbook-production-rocksdb-incidents";

/// Local RocksDB settings. A configured minimum upgrades weaker call-site requests.
#[derive(Clone, Debug)]
pub struct RocksDbConfig {
    pub replication: Option<mako_config::ReplicationSettings>,
    pub path: PathBuf,
    pub create_if_missing: bool,
    pub minimum_durability: Durability,
    pub maximum_batch_operations: NonZeroUsize,
    pub maximum_scan_items: NonZeroUsize,
    pub transaction_lock_timeout: Duration,
    pub transaction_expiration: Duration,
}

impl RocksDbConfig {
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            replication: None,
            path: path.into(),
            create_if_missing: true,
            minimum_durability: Durability::Sync,
            maximum_batch_operations: NonZeroUsize::new(DEFAULT_MAXIMUM_BATCH_OPERATIONS)
                .expect("non-zero constant"),
            maximum_scan_items: NonZeroUsize::new(DEFAULT_MAXIMUM_SCAN_ITEMS)
                .expect("non-zero constant"),
            transaction_lock_timeout: Duration::from_secs(2),
            transaction_expiration: Duration::from_secs(30),
        }
    }

    fn validate(&self) -> StorageResult<()> {
        if self.path.as_os_str().is_empty() {
            return Err(StorageError::invalid(
                "rocksdb_open",
                "database path cannot be empty",
            ));
        }
        duration_millis(self.transaction_lock_timeout, "transaction_lock_timeout")?;
        duration_millis(self.transaction_expiration, "transaction_expiration")?;
        if self.maximum_batch_operations.get() > mako_rocksdb::MAX_BATCH_OPERATIONS {
            return Err(StorageError::invalid(
                "rocksdb_config",
                "batch limit exceeds engine capacity",
            ));
        }
        Ok(())
    }
}

/// Mako OCC+2PC transactions over native RocksDB user rows and a durable local log.
#[derive(Clone)]
pub struct RocksDbAdapter {
    replica_state: Option<Arc<replication::State>>,
    replica_owner: Option<Arc<replication::Owner>>,
    initializing_term: Option<u64>,
    db: Arc<OptimisticTransactionDB>,
    config: Arc<RocksDbConfig>,
    operation_lock: Arc<RwLock<()>>,
    accounting: Arc<accounting::Accounting>,
    next_snapshot_id: Arc<AtomicU64>,
    error_counters: Arc<RocksErrorCounters>,
}

#[derive(Debug, Default)]
struct RocksErrorCounters {
    io: AtomicU64,
    corruption: AtomicU64,
}

impl RocksErrorCounters {
    fn record(&self, kind: StorageErrorKind) {
        match kind {
            StorageErrorKind::Io => {
                self.io.fetch_add(1, Ordering::Relaxed);
            }
            StorageErrorKind::Corruption => {
                self.corruption.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    /// One corruption signal is enough, and nothing but a restart clears it:
    /// the counters live as long as the open database does. An I/O error does
    /// not latch; it may pass, and the caller is told it may retry.
    fn corruption_latched(&self) -> bool {
        self.corruption.load(Ordering::Relaxed) != 0
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RocksDbHealthSignals {
    pub write_stopped: bool,
    pub delayed_write_rate: u64,
    pub pending_compaction_bytes: u64,
    pub running_compactions: u64,
    pub running_flushes: u64,
    pub background_errors: u64,
    pub io_errors: u64,
    pub corruption_signals: u64,
}

impl std::fmt::Debug for RocksDbAdapter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RocksDbAdapter")
            .field("path", &self.config.path)
            .field("minimum_durability", &self.config.minimum_durability)
            .finish_non_exhaustive()
    }
}

impl RocksDbAdapter {
    pub fn open(config: RocksDbConfig) -> StorageResult<Self> {
        config.validate()?;
        let mut options = Options::default();
        options.create_if_missing(config.create_if_missing);
        options.set_max_transactions(64);
        if let Some(replication) = &config.replication {
            replication
                .validate()
                .map_err(|e| StorageError::invalid("replication_config", e.to_string()))?;
            options
                .set_replication(mako_rocksdb::ReplicationOptions {
                    group_id: replication.group_id,
                    replica_id: replication.replica_id,
                    initial_voters: replication.initial_voters.clone(),
                    peers: replication
                        .peers
                        .iter()
                        .map(|p| mako_rocksdb::ReplicaPeer {
                            id: p.id,
                            raft_address: p.raft_address.to_string(),
                            transaction_address: p.transaction_address.to_string(),
                        })
                        .collect(),
                })
                .map_err(|e| map_rocks_error("replication_config", e, None))?;
        }

        let db = OptimisticTransactionDB::open(&options, &config.path)
            .map_err(|error| map_rocks_error("rocksdb_open", error, None))?;

        let replicated = config.replication.is_some();
        let replica_state = replicated.then(|| Arc::new(replication::State::default()));
        let db = match &replica_state {
            Some(state) => state.view(&db, None),
            None => Arc::new(db),
        };
        let accounting = Arc::new(if replicated {
            accounting::Accounting::deferred(db.clone(), &config.path)
        } else {
            accounting::Accounting::open(db.clone(), &config.path)?
        });
        let mut adapter = Self {
            replica_state,
            replica_owner: None,
            initializing_term: None,
            db,
            accounting,
            operation_lock: Arc::new(RwLock::new(())),
            config: Arc::new(config),
            next_snapshot_id: Arc::new(AtomicU64::new(1)),
            error_counters: Arc::new(RocksErrorCounters::default()),
        };
        if replicated {
            adapter.replica_owner = Some(replication::Owner::start(&adapter)?);
        }
        Ok(adapter)
    }

    #[must_use]
    pub(crate) fn recovery_scan_limit(&self) -> NonZeroUsize {
        NonZeroUsize::new(self.config.maximum_scan_items.get().min(1024)).expect("positive limit")
    }

    pub fn path(&self) -> &Path {
        &self.config.path
    }

    pub fn health_signals(&self) -> StorageResult<RocksDbHealthSignals> {
        Ok(RocksDbHealthSignals {
            write_stopped: self.property("rocksdb.is-write-stopped")? != 0,
            delayed_write_rate: self.property("rocksdb.actual-delayed-write-rate")?,
            pending_compaction_bytes: self.property("rocksdb.estimate-pending-compaction-bytes")?,
            running_compactions: self.property("rocksdb.num-running-compactions")?,
            running_flushes: self.property("rocksdb.num-running-flushes")?,
            background_errors: self.property("rocksdb.background-errors")?,
            io_errors: self.error_counters.io.load(Ordering::Relaxed),
            corruption_signals: self.error_counters.corruption.load(Ordering::Relaxed),
        })
    }

    fn property(&self, name: &'static str) -> StorageResult<u64> {
        self.db
            .property_int_value(name)
            .map_err(|error| self.map_error("rocksdb_property", error))?
            .ok_or_else(|| {
                StorageError::unsupported(
                    "rocksdb_property",
                    "required engine property is unavailable",
                )
            })
    }

    fn map_error(&self, operation: &'static str, error: RocksError) -> StorageError {
        map_rocks_error(operation, error, Some(self.error_counters.as_ref()))
    }

    /// Refuses a mutation once corruption has been signalled. Reads stay
    /// open: the recovery procedure inspects and preserves the volume, and a
    /// read cannot make the damage worse. The refusal is not a new signal, so
    /// it is not counted.
    fn refuse_mutation_after_corruption(&self, operation: &'static str) -> StorageResult<()> {
        if self.error_counters.corruption_latched() {
            return Err(StorageError::new(
                StorageErrorKind::Corruption,
                operation,
                false,
                ROCKSDB_CORRUPTION_DIAGNOSTIC,
            ));
        }
        Ok(())
    }

    fn effective_durability(&self, requested: Durability) -> Durability {
        requested.max(self.config.minimum_durability)
    }

    fn validate_batch(&self, batch: &WriteBatch) -> StorageResult<()> {
        if batch.is_empty() {
            return Err(StorageError::invalid(
                "write",
                "write batch cannot be empty",
            ));
        }
        if batch.len() > self.config.maximum_batch_operations.get() {
            return Err(StorageError::invalid(
                "write",
                "write batch exceeds adapter limit",
            ));
        }
        let mut bytes = 0usize;
        for operation in batch.operations() {
            let value_bytes = match operation {
                WriteOperation::Put { value, .. } => value.len(),
                WriteOperation::Delete { .. } => 0,
            };
            bytes = bytes
                .saturating_add(operation.key().len())
                .saturating_add(value_bytes);
            if operation.key().len() > mako_rocksdb::MAX_KEY_BYTES
                || value_bytes > 16 * 1024 * 1024
                || bytes > mako_rocksdb::MAX_BATCH_BYTES
            {
                return Err(StorageError::invalid(
                    "write",
                    "batch exceeds Mako key, value or byte capacity",
                ));
            }
        }
        if batch
            .operations()
            .iter()
            .any(|operation| operation.key().is_empty())
        {
            return Err(StorageError::invalid("write", "keys cannot be empty"));
        }
        Ok(())
    }

    fn validate_scan(&self, request: &ScanRequest) -> StorageResult<()> {
        if request.limit.get() > self.config.maximum_scan_items.get() {
            return Err(StorageError::invalid(
                "scan",
                "scan limit exceeds adapter limit",
            ));
        }
        Ok(())
    }

    fn ensure_resolved(&self) -> StorageResult<()> {
        self.ensure_replica_serving()?;
        let pending = self.db.pending_transactions();
        if pending.is_empty() {
            return Ok(());
        }
        Err(StorageError::new(
            StorageErrorKind::UnknownCommit,
            "pending_transaction",
            false,
            format!("resolve pending Mako transactions before accepting writes: {pending:?}"),
        ))
    }

    fn finish_commit(&self, result: Result<(), RocksError>) -> StorageResult<()> {
        match result {
            Err(error) if error.kind() == RocksErrorKind::UnknownCommit => {
                if let Some(id) = error.transaction_id() {
                    match self.db.resolve(id) {
                        Ok(Outcome::Commit) => return Ok(()),
                        Ok(Outcome::Abort) => {
                            return Err(StorageError::new(
                                StorageErrorKind::Conflict,
                                "transaction_commit",
                                true,
                                "transaction resolved as aborted",
                            ));
                        }
                        Err(_) => {}
                    }
                }
                Err(self.map_error("transaction_commit", error))
            }
            result => result.map_err(|error| self.map_error("transaction_commit", error)),
        }
    }

    // Only a definite abort permits another attempt. Unknown commits retain
    // their original identity and must be resolved before any body is replayed.
    fn retry_conflicts<T>(
        &self,
        mut operation: impl FnMut() -> StorageResult<T>,
    ) -> StorageResult<T> {
        let started = Instant::now();
        for attempt in 0..=64 {
            match operation() {
                Err(error)
                    if error.kind == StorageErrorKind::Conflict
                        && error.retryable
                        && attempt < 64
                        && started.elapsed() < self.config.transaction_lock_timeout =>
                {
                    let remaining = self
                        .config
                        .transaction_lock_timeout
                        .saturating_sub(started.elapsed());
                    thread::sleep(Duration::from_micros(100u64 << attempt.min(6)).min(remaining));
                }
                outcome => return outcome,
            }
        }
        unreachable!("final attempt returns")
    }

    fn conditional_attempt(&self, request: &AtomicWrite) -> StorageResult<CompareAndWriteResult> {
        self.ensure_resolved()?;
        let ranges = self
            .accounting
            .ranges
            .read()
            .map_err(|_| StorageError::invalid("accounting", "range lock unavailable"))?;
        let mut shards = BTreeSet::new();
        for op in request.batch.operations() {
            if let Some((_, range)) = ranges.range(..=op.key().to_vec()).next_back()
                && range.counter_for(op.key()).is_some()
            {
                shards.insert(accounting::shard_for(op.key()));
            }
        }
        let _shards = shards
            .iter()
            .map(|s| {
                self.accounting.write_shards[*s]
                    .lock()
                    .map_err(|_| StorageError::invalid("accounting", "counter lock unavailable"))
            })
            .collect::<StorageResult<Vec<_>>>()?;
        let transaction = self.db.transaction_opt(
            &write_options(self.effective_durability(request.durability)),
            &OptimisticTransactionOptions::default(),
        );
        let staged = (|| -> StorageResult<Option<CompareAndWriteResult>> {
            for (index, condition) in request.conditions.iter().enumerate() {
                let actual = transaction
                    .get_for_update(condition.key(), true)
                    .map_err(|e| self.map_error("condition_read", e))?;
                let matches = match condition {
                    KeyCondition::Missing { .. } => actual.is_none(),
                    KeyCondition::Present { .. } => actual.is_some(),
                    KeyCondition::ValueEquals { value, .. } => actual.as_ref() == Some(value),
                };
                if !matches {
                    return Ok(Some(CompareAndWriteResult::Conflict {
                        failed_condition: index,
                        actual_value: actual,
                    }));
                }
            }
            let mut deltas: BTreeMap<Vec<u8>, i128> = BTreeMap::new();
            for op in request.batch.operations() {
                let key = op.key();
                if let Some((_, range)) = ranges.range(..=key.to_vec()).next_back()
                    && let Some(counter) = range.counter_for(key)
                {
                    let before = transaction
                        .get_for_update(key, true)
                        .map_err(|e| self.map_error("accounting_previous", e))?;
                    let old = before.as_ref().map_or(0, |v| key.len() + v.len()) as i128;
                    let new = match op {
                        WriteOperation::Put { value, .. } => (key.len() + value.len()) as i128,
                        WriteOperation::Delete { .. } => 0,
                    };
                    *deltas.entry(counter).or_default() += new - old;
                }
                match op {
                    WriteOperation::Put { key, value } => transaction.put(key, value),
                    WriteOperation::Delete { key } => transaction.delete(key),
                }
                .map_err(|e| self.map_error("transaction_stage", e))?;
            }
            for (key, delta) in deltas {
                let before = transaction
                    .get_for_update(&key, true)
                    .map_err(|e| self.map_error("accounting_counter", e))?;
                let total = accounting::decode_counter(before.as_deref())?
                    .checked_add(delta)
                    .ok_or_else(|| StorageError::invalid("accounting", "counter overflow"))?;
                transaction
                    .put(key, total.to_be_bytes())
                    .map_err(|e| self.map_error("accounting_counter", e))?;
            }
            Ok(None)
        })();
        match staged {
            Ok(None) => {
                self.finish_commit(transaction.commit())?;
                Ok(CompareAndWriteResult::Applied)
            }
            other => {
                transaction
                    .rollback()
                    .map_err(|e| self.map_error("transaction_rollback", e))?;
                other.map(|r| r.expect("non-commit result"))
            }
        }
    }
}

#[async_trait]
impl KvAdapter for RocksDbAdapter {
    fn accepts_requests(&self) -> bool {
        !self.error_counters.corruption_latched() && self.ensure_replica_serving().is_ok()
    }
    fn is_replicated(&self) -> bool {
        RocksDbAdapter::is_replicated(self)
    }

    async fn get(&self, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        self.ensure_replica_serving()?;
        if key.is_empty() {
            return Err(StorageError::invalid("get", "key cannot be empty"));
        }
        // A standalone read has no write set to certify. Read one published
        // version under a fresh HLC boundary, without contending with writers.
        self.retry_conflicts(|| {
            self.db
                .snapshot()
                .get(key)
                .map_err(|error| self.map_error("get", error))
        })
    }

    async fn scan(&self, request: ScanRequest) -> StorageResult<Vec<KeyValue>> {
        self.ensure_replica_serving()?;
        self.validate_scan(&request)?;
        scan_db(self.db.as_ref(), &request, self.error_counters.as_ref())
    }

    async fn snapshot(&self) -> StorageResult<Box<dyn KvSnapshot>> {
        self.ensure_replica_serving()?;
        let id = SnapshotId(self.next_snapshot_id.fetch_add(1, Ordering::Relaxed));
        let (commands, receiver) = mpsc::channel();
        let (ready, readiness) = mpsc::sync_channel(0);
        let db = Arc::clone(&self.db);
        let error_counters = Arc::clone(&self.error_counters);
        let maximum_scan_items = self.config.maximum_scan_items;
        let worker = thread::Builder::new()
            .name(format!("mako-rocks-snapshot-{}", id.0))
            .spawn(move || serve_snapshot(db, receiver, ready, error_counters))
            .map_err(|_| {
                StorageError::new(
                    StorageErrorKind::Unavailable,
                    "snapshot",
                    true,
                    "snapshot worker could not start",
                )
            })?;
        readiness
            .recv()
            .map_err(|_| snapshot_worker_error("snapshot"))??;
        Ok(Box::new(RocksSnapshot {
            id,
            commands,
            maximum_scan_items,
            worker: Mutex::new(Some(worker)),
        }))
    }

    async fn write(&self, batch: WriteBatch, durability: Durability) -> StorageResult<()> {
        self.refuse_mutation_after_corruption("write")?;
        let _operation = self
            .operation_lock
            .read()
            .map_err(|_| StorageError::invalid("write", "operation lock unavailable"))?;
        self.ensure_resolved()?;
        self.validate_batch(&batch)?;
        if !self
            .accounting
            .ranges
            .read()
            .map_err(|_| StorageError::invalid("accounting", "range lock unavailable"))?
            .is_empty()
        {
            let request = AtomicWrite::unconditional(batch, durability);
            return self
                .retry_conflicts(|| self.conditional_attempt(&request))
                .map(|_| ());
        }
        let options = write_options(self.effective_durability(durability));
        self.retry_conflicts(|| {
            self.finish_commit(self.db.write_opt(build_rocks_batch(&batch), &options))
        })
    }

    async fn compare_and_write(
        &self,
        request: AtomicWrite,
    ) -> StorageResult<CompareAndWriteResult> {
        self.refuse_mutation_after_corruption("compare_and_write")?;
        let _operation = self.operation_lock.read().map_err(|_| {
            StorageError::invalid("compare_and_write", "operation lock unavailable")
        })?;
        request.validate()?;
        self.validate_batch(&request.batch)?;
        self.retry_conflicts(|| self.conditional_attempt(&request))
    }

    async fn begin_transaction(
        &self,
        _mode: TransactionMode,
    ) -> StorageResult<Box<dyn KvTransaction>> {
        Err(StorageError::unsupported(
            "begin_transaction",
            "local adapter exposes atomic compare-and-write transactions",
        ))
    }

    async fn sample_stored_bytes(&self, range: KeyRange) -> StorageResult<Option<u64>> {
        let _exclusive = match self.operation_lock.try_write() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(_) => {
                return Err(StorageError::invalid(
                    "accounting",
                    "operation lock unavailable",
                ));
            }
        };
        self.ensure_resolved()?;
        self.accounting.sample(&range)
    }

    async fn stored_bytes(&self, range: KeyRange) -> StorageResult<u64> {
        self.ensure_replica_serving()?;
        // get_approximate_sizes was the obvious answer and is the wrong one: it
        // reads table statistics that exclude the memtable, so it reported zero
        // for thirty-two kilobytes of freshly written data. A tenant would be
        // measured as holding nothing until a flush happened to occur.
        //
        // So this walks the range instead. It is the reason this is a sampled
        // measurement rather than one taken per request.
        let mut options = ReadOptions::default();
        options.set_iterate_lower_bound(range.start_inclusive.clone());
        options.set_iterate_upper_bound(range.end_exclusive.clone());
        let mut iterator = self.db.raw_iterator_opt(options);
        iterator.seek(&range.start_inclusive);
        let mut total: u64 = 0;
        while iterator.valid() {
            if let (Some(key), Some(value)) = (iterator.key(), iterator.value()) {
                total = total
                    .saturating_add(u64::try_from(key.len() + value.len()).unwrap_or(u64::MAX));
            }
            iterator.next();
        }
        iterator.status().map_err(|error| {
            // The caller only learns that the size is unknown, but a
            // corruption or I/O signal met on the way is still recorded.
            let _signal = self.map_error("stored_bytes", error);
            StorageError::new(
                StorageErrorKind::Unavailable,
                "stored_bytes",
                true,
                "stored size could not be read",
            )
        })?;
        Ok(total)
    }

    async fn count_keys(&self, range: KeyRange) -> StorageResult<u64> {
        self.ensure_replica_serving()?;
        let mut options = ReadOptions::default();
        options.set_iterate_lower_bound(range.start_inclusive.clone());
        options.set_iterate_upper_bound(range.end_exclusive.clone());
        let mut iterator = self.db.raw_iterator_opt(options);
        iterator.seek(&range.start_inclusive);
        let mut total: u64 = 0;
        while iterator.valid() {
            total = total.saturating_add(1);
            iterator.next();
        }
        iterator.status().map_err(|error| {
            let _signal = self.map_error("count_keys", error);
            StorageError::new(
                StorageErrorKind::Unavailable,
                "count_keys",
                true,
                "stored count could not be read",
            )
        })?;
        Ok(total)
    }

    async fn health(&self) -> StorageResult<HealthReport> {
        let started = Instant::now();
        if self.error_counters.corruption_latched() {
            return Ok(HealthReport {
                status: HealthStatus::Unavailable,
                latency: started.elapsed(),
                durability_verified: true,
                safe_diagnostic: Some(ROCKSDB_CORRUPTION_DIAGNOSTIC.to_owned()),
            });
        }
        if self.ensure_replica_serving().is_err() {
            return Ok(HealthReport {
                status: HealthStatus::Unavailable,
                latency: started.elapsed(),
                durability_verified: true,
                safe_diagnostic: Some(
                    "replica is following, recovering, or lacks leader authority".into(),
                ),
            });
        }
        // Replicated readiness observes the lifecycle's fresh-quorum result.
        // A snapshot probe can block in election and is unnecessary here: the
        // replica status already includes the engine/log health fence.
        if self.is_replicated() {
            let resolved = self.ensure_resolved().is_ok();
            return Ok(HealthReport {
                status: if resolved {
                    HealthStatus::Healthy
                } else {
                    HealthStatus::Unavailable
                },
                latency: started.elapsed(),
                durability_verified: true,
                safe_diagnostic: (!resolved)
                    .then(|| "replica is resolving transaction outcomes".into()),
            });
        }
        self.ensure_resolved()?;
        let probe = self
            .db
            .snapshot()
            .get(b"\x01\x10mako-health\x00\x00")
            .map_err(|error| self.map_error("health", error));
        // The probe reads one key and can pass over a damaged block for ever.
        // What decides is whether any operation, the probe included, has met
        // corruption since the database was opened. This is a report, not an
        // error: shutdown asks for health too and must still be able to close
        // the database.
        if self.error_counters.corruption_latched() {
            return Ok(HealthReport {
                status: HealthStatus::Unavailable,
                latency: started.elapsed(),
                durability_verified: true,
                safe_diagnostic: Some(ROCKSDB_CORRUPTION_DIAGNOSTIC.to_owned()),
            });
        }
        probe?;
        Ok(HealthReport {
            status: HealthStatus::Healthy,
            latency: started.elapsed(),
            durability_verified: true,
            safe_diagnostic: None,
        })
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities::new(
            [
                Capability::PointReads,
                Capability::OrderedBoundedScans,
                Capability::RetainedSnapshots,
                Capability::AtomicBatches,
                Capability::AtomicConditionalWrites,
                Capability::DurableRestart,
            ],
            self.config.maximum_batch_operations,
            self.config.maximum_scan_items,
            Durability::Sync,
        )
    }
}

enum SnapshotCommand {
    Get {
        key: Vec<u8>,
        reply: oneshot::Sender<StorageResult<Option<Vec<u8>>>>,
    },
    Scan {
        request: ScanRequest,
        reply: oneshot::Sender<StorageResult<Vec<KeyValue>>>,
    },
    Close,
}

struct RocksSnapshot {
    id: SnapshotId,
    commands: mpsc::Sender<SnapshotCommand>,
    maximum_scan_items: NonZeroUsize,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for RocksSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RocksSnapshot")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl KvSnapshot for RocksSnapshot {
    fn id(&self) -> SnapshotId {
        self.id
    }

    async fn get(&self, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        if key.is_empty() {
            return Err(StorageError::invalid("snapshot_get", "key cannot be empty"));
        }
        let (reply, response) = oneshot::channel();
        self.commands
            .send(SnapshotCommand::Get {
                key: key.to_vec(),
                reply,
            })
            .map_err(|_| snapshot_worker_error("snapshot_get"))?;
        response
            .await
            .map_err(|_| snapshot_worker_error("snapshot_get"))?
    }

    async fn scan(&self, request: ScanRequest) -> StorageResult<Vec<KeyValue>> {
        if request.limit.get() > self.maximum_scan_items.get() {
            return Err(StorageError::invalid(
                "snapshot_scan",
                "scan limit exceeds adapter limit",
            ));
        }
        let (reply, response) = oneshot::channel();
        self.commands
            .send(SnapshotCommand::Scan { request, reply })
            .map_err(|_| snapshot_worker_error("snapshot_scan"))?;
        response
            .await
            .map_err(|_| snapshot_worker_error("snapshot_scan"))?
    }
}

impl Drop for RocksSnapshot {
    fn drop(&mut self) {
        let _ignored = self.commands.send(SnapshotCommand::Close);
        if let Ok(worker) = self.worker.get_mut()
            && let Some(worker) = worker.take()
        {
            let _ignored = worker.join();
        }
    }
}

fn serve_snapshot(
    db: Arc<OptimisticTransactionDB>,
    receiver: mpsc::Receiver<SnapshotCommand>,
    ready: mpsc::SyncSender<StorageResult<()>>,
    error_counters: Arc<RocksErrorCounters>,
) {
    let snapshot = db.snapshot();
    let captured = snapshot
        .timestamp()
        .map(|_| ())
        .map_err(|error| map_rocks_error("snapshot", error, Some(error_counters.as_ref())));
    let failed = captured.is_err();
    if ready.send(captured).is_err() || failed {
        return;
    }
    while let Ok(command) = receiver.recv() {
        match command {
            SnapshotCommand::Get { key, reply } => {
                let result = snapshot.get(key).map_err(|error| {
                    map_rocks_error("snapshot_get", error, Some(error_counters.as_ref()))
                });
                let _ignored = reply.send(result);
            }
            SnapshotCommand::Scan { request, reply } => {
                let result = scan_snapshot(&snapshot, &request, error_counters.as_ref());
                let _ignored = reply.send(result);
            }
            SnapshotCommand::Close => return,
        }
    }
}

fn scan_db(
    db: &OptimisticTransactionDB,
    request: &ScanRequest,
    error_counters: &RocksErrorCounters,
) -> StorageResult<Vec<KeyValue>> {
    let options = bounded_read_options(request);
    let iterator = db.raw_iterator_opt(options);
    collect_iterator(iterator, request, error_counters)
}

fn scan_snapshot(
    snapshot: &SnapshotWithThreadMode<'_, OptimisticTransactionDB>,
    request: &ScanRequest,
    error_counters: &RocksErrorCounters,
) -> StorageResult<Vec<KeyValue>> {
    let options = bounded_read_options(request);
    let iterator = snapshot.raw_iterator_opt(options);
    collect_iterator(iterator, request, error_counters)
}

fn bounded_read_options(request: &ScanRequest) -> ReadOptions {
    let mut options = ReadOptions::default();
    options.set_iterate_lower_bound(request.range.start_inclusive.clone());
    options.set_iterate_upper_bound(request.range.end_exclusive.clone());
    options
}

fn collect_iterator(
    mut iterator: DBRawIteratorWithThreadMode<'_, OptimisticTransactionDB>,
    request: &ScanRequest,
    error_counters: &RocksErrorCounters,
) -> StorageResult<Vec<KeyValue>> {
    match request.direction {
        ScanDirection::Forward => iterator.seek(&request.range.start_inclusive),
        ScanDirection::Reverse => iterator.seek_for_prev(&request.range.end_exclusive),
    }
    let mut entries = Vec::with_capacity(request.limit.get());
    while iterator.valid() && entries.len() < request.limit.get() {
        let (key, value) = iterator.item().ok_or_else(|| {
            StorageError::new(
                StorageErrorKind::Internal,
                "scan",
                false,
                "RocksDB iterator was valid without an item",
            )
        })?;
        if !request.range.contains(key) {
            match request.direction {
                ScanDirection::Forward => iterator.next(),
                ScanDirection::Reverse => iterator.prev(),
            }
            continue;
        }
        entries.push(KeyValue {
            key: key.to_vec(),
            value: value.to_vec(),
        });
        match request.direction {
            ScanDirection::Forward => iterator.next(),
            ScanDirection::Reverse => iterator.prev(),
        }
    }
    iterator
        .status()
        .map_err(|error| map_rocks_error("scan", error, Some(error_counters)))?;
    Ok(entries)
}

fn build_rocks_batch(batch: &WriteBatch) -> EngineBatch {
    let mut rocks_batch = EngineBatch::default();
    for operation in batch.operations() {
        match operation {
            WriteOperation::Put { key, value } => rocks_batch.put(key, value),
            WriteOperation::Delete { key } => rocks_batch.delete(key),
        }
    }
    rocks_batch
}

fn write_options(_durability: Durability) -> WriteOptions {
    // The engine upgrades every request to its synchronous durable decision log.
    let mut options = WriteOptions::default();
    options.set_sync(true);
    options
}

fn duration_millis(duration: Duration, field: &'static str) -> StorageResult<i64> {
    i64::try_from(duration.as_millis())
        .ok()
        .filter(|millis| *millis > 0)
        .ok_or_else(|| StorageError::invalid("rocksdb_config", format!("{field} is out of range")))
}

fn snapshot_worker_error(operation: &'static str) -> StorageError {
    StorageError::new(
        StorageErrorKind::Unavailable,
        operation,
        true,
        "snapshot worker is unavailable",
    )
}

fn map_rocks_error(
    operation: &'static str,
    error: RocksError,
    counters: Option<&RocksErrorCounters>,
) -> StorageError {
    let (kind, retryable, message) = classify_rocks_error(error.kind());
    if let Some(counters) = counters {
        counters.record(kind);
    }
    let message = if kind == StorageErrorKind::UnknownCommit {
        format!("{message}; transaction={:?}", error.transaction_id())
    } else {
        message.to_owned()
    };
    StorageError::new(kind, operation, retryable, message)
}

fn classify_rocks_error(kind: RocksErrorKind) -> (StorageErrorKind, bool, &'static str) {
    match kind {
        RocksErrorKind::Corruption => (
            StorageErrorKind::Corruption,
            false,
            "RocksDB reported corruption",
        ),
        RocksErrorKind::InvalidArgument => (
            StorageErrorKind::InvalidRequest,
            false,
            "Mako rejected the request",
        ),
        RocksErrorKind::NotSupported => (
            StorageErrorKind::Unsupported,
            false,
            "Mako does not support the operation",
        ),
        RocksErrorKind::Busy | RocksErrorKind::TryAgain | RocksErrorKind::Aborted => {
            (StorageErrorKind::Conflict, true, "Mako transaction aborted")
        }
        RocksErrorKind::IOError => (StorageErrorKind::Io, true, "Mako storage is unavailable"),
        RocksErrorKind::Incomplete => (
            StorageErrorKind::Io,
            false,
            "Mako storage result is incomplete",
        ),
        RocksErrorKind::UnknownCommit => (
            StorageErrorKind::UnknownCommit,
            false,
            "Mako commit outcome is unresolved; do not replay",
        ),
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use tempfile::TempDir;

    use super::*;
    use crate::KeyRange;

    fn open(path: &Path) -> RocksDbAdapter {
        RocksDbAdapter::open(RocksDbConfig::new(path)).expect("open RocksDB")
    }

    fn put(key: &[u8], value: &[u8]) -> WriteBatch {
        let mut batch = WriteBatch::new();
        batch.put(key, value);
        batch
    }

    fn conditional_put(key: &[u8], value: &[u8]) -> AtomicWrite {
        AtomicWrite {
            conditions: vec![KeyCondition::Missing { key: key.to_vec() }],
            batch: put(key, value),
            durability: Durability::Sync,
        }
    }

    #[test]
    fn a_corruption_signal_fails_health_and_readiness_until_restart() {
        let directory = TempDir::new().expect("temporary directory");
        let path = directory.path().join("rocksdb");
        let adapter = open(&path);
        let clone = adapter.clone();
        let ready = block_on(crate::check_storage_readiness(&adapter, Durability::Sync));
        assert!(ready.is_ready(), "{ready}");
        assert_eq!(ready.operator_diagnostic(), None);

        adapter.error_counters.record(StorageErrorKind::Corruption);

        // Every handle on the open database reports it, not only the one that
        // met the signal.
        for handle in [&adapter, &clone] {
            let health = block_on(handle.health()).expect("health stays a report");
            assert_eq!(health.status, HealthStatus::Unavailable);
            assert_eq!(
                health.safe_diagnostic.as_deref(),
                Some(ROCKSDB_CORRUPTION_DIAGNOSTIC)
            );
            let readiness = block_on(crate::check_storage_readiness(handle, Durability::Sync));
            assert!(!readiness.is_ready());
            assert_eq!(
                readiness.failures,
                vec![crate::ReadinessFailure::HealthNotHealthy(
                    HealthStatus::Unavailable
                )]
            );
            assert_eq!(
                readiness.operator_diagnostic(),
                Some(ROCKSDB_CORRUPTION_DIAGNOSTIC)
            );
            assert!(
                readiness
                    .to_string()
                    .ends_with("#runbook-production-rocksdb-incidents"),
                "{readiness}"
            );
        }
        // It stays that way however often it is asked.
        assert!(!block_on(crate::check_storage_readiness(&adapter, Durability::Sync)).is_ready());

        // Restarting on the same volume is the runbook's next step, and a
        // freshly opened database has met no corruption yet.
        drop(adapter);
        drop(clone);
        let reopened = open(&path);
        assert!(block_on(crate::check_storage_readiness(&reopened, Durability::Sync)).is_ready());
    }

    #[test]
    fn a_corruption_signal_refuses_every_mutation_and_keeps_reads() {
        let directory = TempDir::new().expect("temporary directory");
        let adapter = open(&directory.path().join("rocksdb"));
        block_on(adapter.write(put(b"kept", b"before"), Durability::Sync)).expect("seed");

        adapter.error_counters.record(StorageErrorKind::Corruption);

        let write = block_on(adapter.write(put(b"kept", b"after"), Durability::Sync))
            .expect_err("write is refused");
        assert_eq!(write.kind, StorageErrorKind::Corruption);
        assert!(!write.retryable);
        let conditional = block_on(adapter.compare_and_write(conditional_put(b"new", b"value")))
            .expect_err("conditional write is refused");
        assert_eq!(conditional.kind, StorageErrorKind::Corruption);
        assert!(!conditional.retryable);
        let mut delete = WriteBatch::new();
        delete.delete(b"kept");
        assert_eq!(
            block_on(adapter.write(delete, Durability::Sync))
                .expect_err("delete is refused")
                .kind,
            StorageErrorKind::Corruption
        );

        // Nothing was written, and what was there can still be read.
        assert_eq!(
            block_on(adapter.get(b"kept")).expect("read"),
            Some(b"before".to_vec())
        );
        assert_eq!(block_on(adapter.get(b"new")).expect("read"), None);
        let snapshot = block_on(adapter.snapshot()).expect("snapshot");
        assert_eq!(
            block_on(snapshot.get(b"kept")).expect("snapshot read"),
            Some(b"before".to_vec())
        );
        // A refused mutation is not another corruption signal.
        assert_eq!(
            adapter
                .health_signals()
                .expect("signals")
                .corruption_signals,
            1
        );
    }

    #[test]
    fn an_io_signal_alone_neither_fails_readiness_nor_refuses_writes() {
        let directory = TempDir::new().expect("temporary directory");
        let adapter = open(&directory.path().join("rocksdb"));
        adapter.error_counters.record(StorageErrorKind::Io);
        adapter.error_counters.record(StorageErrorKind::Timeout);

        assert_eq!(adapter.health_signals().expect("signals").io_errors, 1);
        assert!(block_on(crate::check_storage_readiness(&adapter, Durability::Sync)).is_ready());
        block_on(adapter.write(put(b"key", b"value"), Durability::Sync)).expect("write");
        assert_eq!(
            block_on(adapter.compare_and_write(conditional_put(b"other", b"value")))
                .expect("conditional write"),
            CompareAndWriteResult::Applied
        );
    }

    #[test]
    fn rocksdb_error_kinds_map_to_corruption_and_io() {
        assert_eq!(
            classify_rocks_error(RocksErrorKind::Corruption),
            (
                StorageErrorKind::Corruption,
                false,
                "RocksDB reported corruption"
            )
        );
        let (io, retryable, _) = classify_rocks_error(RocksErrorKind::IOError);
        assert_eq!((io, retryable), (StorageErrorKind::Io, true));
        let (busy, retryable, _) = classify_rocks_error(RocksErrorKind::Busy);
        assert_eq!((busy, retryable), (StorageErrorKind::Conflict, true));
        // The text an operator reads fits the readiness detail a service may
        // publish: bounded and without control characters.
        assert!(ROCKSDB_CORRUPTION_DIAGNOSTIC.len() < 256);
        assert!(!ROCKSDB_CORRUPTION_DIAGNOSTIC.chars().any(char::is_control));
        assert!(!ROCKSDB_CORRUPTION_DIAGNOSTIC.contains([';', ',', ' ']));
    }

    #[test]
    fn a_read_that_meets_a_damaged_block_stops_mutations_and_readiness() {
        let directory = TempDir::new().expect("temporary directory");
        let path = directory.path().join("rocksdb");
        let adapter = open(&path);
        // Values RocksDB cannot shrink, so the table file holds them as they
        // are and damage anywhere in its first half lands in a data block.
        let mut batch = WriteBatch::new();
        for index in 0..64_u32 {
            let value = blake3::hash(&index.to_be_bytes()).as_bytes().repeat(16);
            batch.put(format!("damaged/{index:04}").into_bytes(), value);
        }
        block_on(adapter.write(batch, Durability::Sync)).expect("seed");
        drop(adapter);
        // Flush through the native fixture while the Mako owner is stopped.
        // Cloud's production API intentionally has no checkpoint/flush export.
        let options = rocksdb::Options::default();
        let families = rocksdb::DB::list_cf(&options, &path).expect("column families");
        let native = rocksdb::DB::open_cf(&options, &path, families).expect("native fixture");
        native.flush().expect("flush to a table file");
        let table = native
            .live_files()
            .expect("native table files")
            .into_iter()
            .find(|file| file.column_family_name == "default")
            .map(|file| path.join(file.name.trim_start_matches('/')))
            .expect("one user-row table file");
        drop(native);

        let mut bytes = std::fs::read(&table).expect("read table file");
        let damaged_until = bytes.len() / 2;
        for byte in &mut bytes[..damaged_until] {
            *byte ^= 0xA5;
        }
        std::fs::write(&table, bytes).expect("damage the table file");

        // Mako may detect the damaged application image during recovery.
        // Otherwise the first read must latch it before another mutation.
        let adapter = match RocksDbAdapter::open(RocksDbConfig::new(&path)) {
            Ok(adapter) => adapter,
            Err(error) => {
                assert_eq!(error.kind, StorageErrorKind::Corruption);
                assert!(!error.retryable);
                assert!(path.exists(), "recovery preserves the damaged volume");
                return;
            }
        };
        let read = block_on(adapter.get(b"damaged/0000")).expect_err("read meets the damage");
        assert_eq!(read.kind, StorageErrorKind::Corruption);
        assert!(!read.retryable);

        let readiness = block_on(crate::check_storage_readiness(&adapter, Durability::Sync));
        assert!(!readiness.is_ready());
        assert_eq!(
            readiness.operator_diagnostic(),
            Some(ROCKSDB_CORRUPTION_DIAGNOSTIC)
        );
        assert_eq!(
            block_on(adapter.write(put(b"elsewhere", b"value"), Durability::Sync))
                .expect_err("write is refused")
                .kind,
            StorageErrorKind::Corruption
        );
    }

    #[test]
    fn cloud_limits_stream_ten_thousand_rows_and_large_values() {
        block_on(async {
            let directory = TempDir::new().unwrap();
            let adapter = open(&directory.path().join("db"));
            let caps = adapter.capabilities();
            assert!(caps.supports(Capability::RetainedSnapshots));
            assert!(!caps.supports(Capability::StableSnapshots));
            let mut batch = WriteBatch::new();
            for n in 0..10_000u32 {
                batch.put(format!("row/{n:05}"), n.to_be_bytes());
            }
            adapter.write(batch, Durability::Sync).await.unwrap();
            let range = KeyRange::new(b"row/".to_vec(), b"row0".to_vec()).unwrap();
            assert_eq!(adapter.count_keys(range.clone()).await.unwrap(), 10_000);
            let snapshot = adapter.snapshot().await.unwrap();
            for direction in [ScanDirection::Forward, ScanDirection::Reverse] {
                let rows = snapshot
                    .scan(ScanRequest::new(
                        range.clone(),
                        direction,
                        NonZeroUsize::new(10_000).unwrap(),
                    ))
                    .await
                    .unwrap();
                assert_eq!(rows.len(), 10_000);
                let expected = if direction == ScanDirection::Forward {
                    b"row/00000"
                } else {
                    b"row/09999"
                };
                assert_eq!(rows[0].key, expected);
            }
            let value = vec![7; 12 * 1024 * 1024];
            for n in 0..3 {
                adapter
                    .write(put(format!("big/{n}").as_bytes(), &value), Durability::Sync)
                    .await
                    .unwrap();
            }
            let range = KeyRange::new(b"big/".to_vec(), b"big0".to_vec()).unwrap();
            assert_eq!(adapter.count_keys(range.clone()).await.unwrap(), 3);
            assert_eq!(
                adapter.stored_bytes(range).await.unwrap(),
                3 * (value.len() + 5) as u64
            );
            let mut too_large = WriteBatch::new();
            for n in 0..3 {
                too_large.put(format!("reject/{n}"), &value);
            }
            assert_eq!(
                adapter
                    .write(too_large, Durability::Sync)
                    .await
                    .unwrap_err()
                    .kind,
                StorageErrorKind::InvalidRequest
            );
            assert_eq!(adapter.get(b"reject/0").await.unwrap(), None);
        });
    }

    #[test]
    fn long_index_keys_and_maximum_native_keys_round_trip() {
        block_on(async {
            let directory = TempDir::new().unwrap();
            let path = directory.path().join("db");
            let adapter = open(&path);
            let keyspace =
                crate::TenantKeyspace::new(b"project".to_vec(), b"environment".to_vec()).unwrap();
            // Embedded zero bytes exercise the codec's worst-case doubling.
            let components = vec![vec![0; 16 * 1024]; 4];
            let key = keyspace
                .index_entry_key(b"collection", b"compound", &components, b"document")
                .unwrap();
            assert!(key.len() > 128 * 1024);
            let maximum = vec![254; mako_rocksdb::MAX_KEY_BYTES];
            for key in [&key, &maximum] {
                adapter
                    .write(put(key, b"old"), Durability::Sync)
                    .await
                    .unwrap();
                let view = adapter.snapshot().await.unwrap();
                adapter
                    .write(put(key, b"new"), Durability::Sync)
                    .await
                    .unwrap();
                assert_eq!(view.get(key).await.unwrap(), Some(b"old".to_vec()));
                assert_eq!(adapter.get(key).await.unwrap(), Some(b"new".to_vec()));
                for direction in [ScanDirection::Forward, ScanDirection::Reverse] {
                    let mut upper = key.to_vec();
                    if key == &maximum {
                        *upper.last_mut().unwrap() = 255;
                    } else {
                        upper.push(0);
                    }
                    let range = KeyRange::new(key.to_vec(), upper).unwrap();
                    let rows = view
                        .scan(ScanRequest::new(
                            range,
                            direction,
                            NonZeroUsize::new(1).unwrap(),
                        ))
                        .await
                        .unwrap();
                    assert_eq!(rows[0].key.as_slice(), key.as_slice());
                    assert_eq!(rows[0].value, b"old");
                }
            }
            drop(adapter);
            let reopened = open(&path);
            assert_eq!(reopened.get(&key).await.unwrap(), Some(b"new".to_vec()));
            assert_eq!(reopened.get(&maximum).await.unwrap(), Some(b"new".to_vec()));
        });
    }

    #[test]
    fn uncertain_commit_resolution_never_reexecutes_the_body() {
        struct Resolver(Option<Outcome>);
        impl mako_rocksdb::backend::Backend for Resolver {
            fn column_families(&self) -> Vec<(String, u64)> {
                vec![("default".into(), 1)]
            }
            fn validate_write(&self, _: &WriteOptions) -> Result<(), RocksError> {
                Ok(())
            }
            fn begin(&self) -> Result<Box<dyn mako_rocksdb::backend::Session>, RocksError> {
                panic!("resolution must not start a replacement transaction")
            }
            fn resolve(&self, _: mako_rocksdb::TransactionId) -> Result<Outcome, RocksError> {
                self.0
                    .ok_or_else(|| RocksError::new(RocksErrorKind::UnknownCommit, "unavailable"))
            }
        }
        let id = mako_rocksdb::TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 1,
            attempt: 1,
        };
        for outcome in [Some(Outcome::Commit), Some(Outcome::Abort), None] {
            let db = Arc::new(
                OptimisticTransactionDB::from_backend(Arc::new(Resolver(outcome))).unwrap(),
            );
            let adapter = RocksDbAdapter {
                replica_state: None,
                replica_owner: None,
                initializing_term: None,
                accounting: Arc::new(accounting::Accounting::testing(db.clone())),
                operation_lock: Arc::new(RwLock::new(())),
                db,
                config: Arc::new(RocksDbConfig::new("unused")),
                next_snapshot_id: Arc::new(AtomicU64::new(1)),
                error_counters: Arc::new(RocksErrorCounters::default()),
            };
            let result = adapter.finish_commit(Err(RocksError::new(
                RocksErrorKind::UnknownCommit,
                "lost reply",
            )
            .with_transaction(id)));
            match outcome {
                Some(Outcome::Commit) => assert!(result.is_ok()),
                Some(Outcome::Abort) => {
                    let error = result.unwrap_err();
                    assert_eq!(error.kind, StorageErrorKind::Conflict);
                    assert!(error.retryable);
                }
                None => {
                    let error = result.unwrap_err();
                    assert_eq!(error.kind, StorageErrorKind::UnknownCommit);
                    assert!(!error.retryable);
                    assert!(error.message.contains("incarnation: 1"));
                }
            }
        }
    }

    #[test]
    fn concurrent_conditional_writes_return_one_winner_and_logical_conflicts() {
        let directory = TempDir::new().expect("temporary directory");
        let adapter = open(&directory.path().join("rocksdb"));
        let barrier = Arc::new(std::sync::Barrier::new(16));
        let workers: Vec<_> = (0..16)
            .map(|worker| {
                let adapter = adapter.clone();
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    let mut batch = WriteBatch::new();
                    let conditions = (0..128)
                        .map(|index| {
                            let key = format!("contended-{index:03}").into_bytes();
                            batch.put(&key, worker.to_string().as_bytes());
                            KeyCondition::Missing { key }
                        })
                        .collect();
                    barrier.wait();
                    block_on(adapter.compare_and_write(AtomicWrite {
                        conditions,
                        batch,
                        durability: Durability::Sync,
                    }))
                })
            })
            .collect();
        let outcomes: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().expect("worker"))
            .collect();
        assert!(
            outcomes.iter().all(Result::is_ok),
            "contention must yield logical conflicts: {outcomes:?}"
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|result| matches!(result, Ok(CompareAndWriteResult::Applied)))
                .count(),
            1
        );
        let winner = block_on(adapter.get(b"contended-000"))
            .expect("read")
            .expect("winner");
        for index in 0..128 {
            assert_eq!(
                block_on(adapter.get(format!("contended-{index:03}").as_bytes())).expect("read"),
                Some(winner.clone())
            );
        }
    }

    #[test]
    fn sync_acknowledged_write_survives_reopen() {
        block_on(async {
            let directory = TempDir::new().expect("temporary directory");
            let path = directory.path().join("rocksdb");
            let adapter = open(&path);
            adapter
                .write(put(b"durable", b"value"), Durability::Sync)
                .await
                .expect("durable write");
            drop(adapter);

            let reopened = open(&path);
            assert_eq!(
                reopened.get(b"durable").await.expect("read after reopen"),
                Some(b"value".to_vec())
            );
        });
    }

    #[test]
    fn retained_snapshot_excludes_updates_with_newer_hlc() {
        block_on(async {
            let directory = TempDir::new().expect("temporary directory");
            let adapter = open(&directory.path().join("rocksdb"));
            adapter
                .write(put(b"key", b"old"), Durability::Sync)
                .await
                .expect("seed");
            let snapshot = adapter.snapshot().await.expect("snapshot");
            adapter
                .write(put(b"key", b"new"), Durability::Sync)
                .await
                .expect("update");

            assert_eq!(
                snapshot.get(b"key").await.expect("snapshot get"),
                Some(b"old".to_vec())
            );
            assert_eq!(
                adapter.get(b"key").await.expect("current get"),
                Some(b"new".to_vec())
            );
        });
    }

    #[test]
    fn bounded_iterators_honor_order_and_limit() {
        block_on(async {
            let directory = TempDir::new().expect("temporary directory");
            let adapter = open(&directory.path().join("rocksdb"));
            let mut batch = WriteBatch::new();
            for key in [b"a", b"b", b"c", b"d"] {
                batch.put(key, key);
            }
            adapter.write(batch, Durability::Sync).await.expect("seed");
            let request = ScanRequest::new(
                KeyRange::new(b"b".to_vec(), b"e".to_vec()).expect("range"),
                ScanDirection::Reverse,
                NonZeroUsize::new(2).expect("non-zero"),
            );
            let entries = adapter.scan(request).await.expect("scan");

            assert_eq!(
                entries
                    .iter()
                    .map(|entry| entry.key.as_slice())
                    .collect::<Vec<_>>(),
                [b"d", b"c"]
            );
        });
    }

    #[test]
    fn conditional_transaction_commits_all_or_conflicts() {
        block_on(async {
            let directory = TempDir::new().expect("temporary directory");
            let adapter = open(&directory.path().join("rocksdb"));
            adapter
                .write(put(b"revision", b"one"), Durability::Sync)
                .await
                .expect("seed");
            let mut winner_batch = WriteBatch::new();
            winner_batch.put(b"revision", b"two");
            winner_batch.put(b"derived", b"present");
            let winner = adapter
                .compare_and_write(AtomicWrite {
                    conditions: vec![KeyCondition::ValueEquals {
                        key: b"revision".to_vec(),
                        value: b"one".to_vec(),
                    }],
                    batch: winner_batch,
                    durability: Durability::Sync,
                })
                .await
                .expect("winner");
            let mut loser_batch = WriteBatch::new();
            loser_batch.put(b"revision", b"three");
            loser_batch.delete(b"derived");
            let loser = adapter
                .compare_and_write(AtomicWrite {
                    conditions: vec![KeyCondition::ValueEquals {
                        key: b"revision".to_vec(),
                        value: b"one".to_vec(),
                    }],
                    batch: loser_batch,
                    durability: Durability::Sync,
                })
                .await
                .expect("loser result");

            assert_eq!(winner, CompareAndWriteResult::Applied);
            assert!(matches!(loser, CompareAndWriteResult::Conflict { .. }));
            assert_eq!(
                adapter.get(b"revision").await.expect("revision"),
                Some(b"two".to_vec())
            );
            assert_eq!(
                adapter.get(b"derived").await.expect("derived"),
                Some(b"present".to_vec())
            );
        });
    }
}
