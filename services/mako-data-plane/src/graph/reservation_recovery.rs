//! Exercise the local data plane's shared allocator against a real journal.
use std::{
    num::NonZeroU64,
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use futures::{FutureExt, executor::block_on};
use mako_documents::{DocumentEngine, EnvironmentSequencer, SequenceLease, SequencerError};
use mako_storage::{
    AdapterCapabilities, AtomicWrite, CompareAndWriteResult, Durability, HealthReport, KeyRange,
    KeyValue, KvAdapter, KvSnapshot, KvTransaction, RocksDbAdapter, RocksDbConfig, ScanRequest,
    StorageError, StorageErrorKind, StorageResult, TransactionMode, WriteBatch,
};
use tempfile::TempDir;

use super::test_support::tenant;

#[derive(Clone, Copy)]
enum Reply {
    Success,
    UnknownBefore,
    UnknownAfter,
    IoAfter,
    CancelAfter,
    CompetingWrite,
}

// Only lease requests go through this wrapper. Startup recovery runs on the
// real adapter after every handle of the previous owner has been dropped.
struct Reservations {
    db: RocksDbAdapter,
    replies: Vec<Reply>,
    attempts: AtomicUsize,
}

#[async_trait]
impl KvAdapter for Reservations {
    async fn compare_and_write(
        &self,
        request: AtomicWrite,
    ) -> StorageResult<CompareAndWriteResult> {
        assert_eq!(request.durability, Durability::Sync);
        assert_eq!(request.conditions.len(), 1);
        let attempt = self.attempts.fetch_add(1, Ordering::Relaxed);
        let reply = self.replies.get(attempt).copied().unwrap_or(Reply::Success);
        match reply {
            Reply::Success => return self.db.compare_and_write(request).await,
            Reply::CompetingWrite => {
                // Another writer wins this exact CAS. Our rejection is definite.
                assert_eq!(
                    self.db.compare_and_write(request.clone()).await?,
                    CompareAndWriteResult::Applied
                );
                return self.db.compare_and_write(request).await;
            }
            Reply::UnknownAfter | Reply::IoAfter | Reply::CancelAfter => {
                assert_eq!(
                    self.db.compare_and_write(request).await?,
                    CompareAndWriteResult::Applied
                );
                if matches!(reply, Reply::CancelAfter) {
                    return std::future::pending().await;
                }
            }
            Reply::UnknownBefore => {}
        }
        Err(StorageError::new(
            if matches!(reply, Reply::IoAfter) {
                StorageErrorKind::Io
            } else {
                StorageErrorKind::UnknownCommit
            },
            "transaction_commit",
            false,
            "lost reservation reply",
        ))
    }

    async fn get(&self, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        self.db.get(key).await
    }
    async fn scan(&self, request: ScanRequest) -> StorageResult<Vec<KeyValue>> {
        self.db.scan(request).await
    }
    async fn snapshot(&self) -> StorageResult<Box<dyn KvSnapshot>> {
        self.db.snapshot().await
    }
    async fn write(&self, batch: WriteBatch, durability: Durability) -> StorageResult<()> {
        self.db.write(batch, durability).await
    }
    async fn begin_transaction(
        &self,
        mode: TransactionMode,
    ) -> StorageResult<Box<dyn KvTransaction>> {
        self.db.begin_transaction(mode).await
    }
    async fn stored_bytes(&self, range: KeyRange) -> StorageResult<u64> {
        self.db.stored_bytes(range).await
    }
    async fn count_keys(&self, range: KeyRange) -> StorageResult<u64> {
        self.db.count_keys(range).await
    }
    async fn health(&self) -> StorageResult<HealthReport> {
        self.db.health().await
    }
    fn capabilities(&self) -> AdapterCapabilities {
        self.db.capabilities()
    }
}

fn open(dir: &TempDir, replies: Vec<Reply>) -> (Arc<Reservations>, DocumentEngine) {
    let config = RocksDbConfig::new(dir.path().join("data"));
    let adapter = Arc::new(Reservations {
        db: block_on(RocksDbAdapter::open_recovered(config)).unwrap(),
        replies,
        attempts: AtomicUsize::new(0),
    });
    let engine = DocumentEngine::after_recovery(adapter.clone());
    (adapter, engine)
}

fn sequencer(engine: &DocumentEngine) -> EnvironmentSequencer {
    engine
        .scope_sequencer(&tenant(), &tenant(), Durability::Wal)
        .unwrap()
}

fn lease(seq: &EnvironmentSequencer, count: u64) -> Result<SequenceLease, SequencerError> {
    block_on(seq.lease(NonZeroU64::new(count).unwrap()))
}

fn expect_unknown(error: SequencerError) {
    assert!(
        matches!(
            error,
            SequencerError::Storage(StorageError {
                kind: StorageErrorKind::UnknownCommit,
                ..
            })
        ),
        "{error:?}"
    );
}

fn check_restart(dir: &TempDir, last_issued: u64) {
    let (_, engine) = open(dir, vec![]);
    let seq = sequencer(&engine);
    let high = block_on(seq.committed_high_water()).unwrap();
    assert!(high >= last_issued);
    // A retry must not burn another block for each missing reply.
    assert_eq!(high, last_issued.next_multiple_of(64));
    assert_eq!(lease(&seq, 1).unwrap().issue(), Some(high + 1));
}

#[test]
fn two_unknown_replies_do_not_consume_the_first_position() {
    for fault in [Reply::UnknownAfter, Reply::UnknownBefore] {
        let dir = TempDir::new().unwrap();
        {
            let (adapter, engine) = open(&dir, vec![fault, fault]);
            let seq = sequencer(&engine);
            for _ in 0..2 {
                expect_unknown(lease(&seq, 1).unwrap_err());
                assert!(matches!(
                    block_on(seq.mark_aborted(1)),
                    Err(SequencerError::PositionNotAllocated(1))
                ));
            }
            assert_eq!(lease(&seq, 1).unwrap().issue(), Some(1));
            assert_eq!(adapter.attempts.load(Ordering::Relaxed), 3);
            assert_eq!(lease(&seq, 1).unwrap().issue(), Some(2));
            assert_eq!(adapter.attempts.load(Ordering::Relaxed), 3);
        }
        check_restart(&dir, 2);
    }
}

#[test]
fn concurrent_callers_recover_the_tail_after_two_unknown_extensions() {
    for fault in [Reply::UnknownAfter, Reply::UnknownBefore] {
        let dir = TempDir::new().unwrap();
        {
            let (adapter, engine) = open(&dir, vec![Reply::Success, fault, fault]);
            // One previously forced position remains. Every request spans it.
            assert_eq!(lease(&sequencer(&engine), 63).unwrap().end_exclusive(), 64);
            let barrier = Barrier::new(8);
            let mut issued = Vec::new();
            let mut unknowns = 0;
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..8)
                    .map(|_| {
                        let seq = sequencer(&engine);
                        let barrier = &barrier;
                        scope.spawn(move || {
                            barrier.wait();
                            lease(&seq, 2)
                        })
                    })
                    .collect();
                for handle in handles {
                    match handle.join().unwrap() {
                        Ok(mut slice) => issued.extend(std::iter::from_fn(|| slice.issue())),
                        Err(error) => {
                            expect_unknown(error);
                            unknowns += 1;
                        }
                    }
                }
            });
            issued.sort_unstable();
            assert_eq!(unknowns, 2);
            assert_eq!(issued, (64..76).collect::<Vec<_>>());
            assert_eq!(adapter.attempts.load(Ordering::Relaxed), 4);
        }
        check_restart(&dir, 75);
    }
}

#[test]
fn changed_request_size_after_mixed_failures_still_requires_a_fresh_force() {
    let dir = TempDir::new().unwrap();
    let (adapter, engine) = open(
        &dir,
        vec![Reply::Success, Reply::UnknownAfter, Reply::UnknownBefore],
    );
    let seq = sequencer(&engine);
    assert_eq!(lease(&seq, 1).unwrap().issue(), Some(1));
    expect_unknown(lease(&seq, 64).unwrap_err());
    expect_unknown(lease(&seq, 200).unwrap_err());
    // The stored value is the first attempted end. Even a smaller request
    // must re-establish a forced bound before consuming this reservation.
    assert_eq!(lease(&seq, 1).unwrap().issue(), Some(2));
    assert_eq!(adapter.attempts.load(Ordering::Relaxed), 4);
}

#[test]
fn io_error_and_cancellation_after_commit_do_not_authorize_issuance() {
    let dir = TempDir::new().unwrap();
    let (adapter, engine) = open(&dir, vec![Reply::IoAfter, Reply::CancelAfter]);
    let seq = sequencer(&engine);
    assert!(matches!(
        lease(&seq, 1),
        Err(SequencerError::Storage(StorageError {
            kind: StorageErrorKind::Io,
            ..
        }))
    ));
    // Drop the second future while the adapter is holding its reply.
    assert!(seq.lease(NonZeroU64::MIN).now_or_never().is_none());
    assert_eq!(adapter.attempts.load(Ordering::Relaxed), 2);
    assert_eq!(lease(&seq, 1).unwrap().issue(), Some(1));
    assert_eq!(adapter.attempts.load(Ordering::Relaxed), 3);
}

#[test]
fn other_allocators_are_refused_even_after_an_unknown_reply() {
    for fault in [
        Reply::UnknownAfter,
        Reply::UnknownBefore,
        Reply::CompetingWrite,
    ] {
        let dir = TempDir::new().unwrap();
        let (adapter, engine) = open(&dir, vec![fault]);
        let seq = sequencer(&engine);
        let error = lease(&seq, 1).unwrap_err();
        if matches!(fault, Reply::CompetingWrite) {
            assert!(matches!(error, SequencerError::InvalidStoredPosition));
        } else {
            expect_unknown(error);
            let other = DocumentEngine::new(Arc::new(adapter.db.clone()));
            lease(&sequencer(&other), 7).unwrap();
        }
        for _ in 0..2 {
            assert!(matches!(
                lease(&seq, 1),
                Err(SequencerError::InvalidStoredPosition)
            ));
        }
        assert_eq!(adapter.attempts.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn a_known_foreign_extension_also_blocks_smaller_cached_leases() {
    let dir = TempDir::new().unwrap();
    let (adapter, engine) = open(&dir, vec![Reply::Success, Reply::CompetingWrite]);
    let seq = sequencer(&engine);
    assert_eq!(lease(&seq, 63).unwrap().start(), 1);
    // A competing writer wins the extension. Even a one-position
    // request must now refuse this environment's conflicting ownership.
    for size in [2, 1, 2] {
        assert!(matches!(
            lease(&seq, size),
            Err(SequencerError::InvalidStoredPosition)
        ));
    }
    assert_eq!(adapter.attempts.load(Ordering::Relaxed), 2);
}
