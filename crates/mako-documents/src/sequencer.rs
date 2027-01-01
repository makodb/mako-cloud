use std::{
    collections::HashMap,
    error::Error,
    fmt,
    num::NonZeroU64,
    ops::Range,
    sync::{Arc, Mutex},
};

use futures::lock::Mutex as AsyncMutex;

use mako_api::{ScopeError, TenantScope};
use mako_storage::{
    AtomicWrite, CompareAndWriteResult, Durability, KeyCodecError, KeyCondition, KvAdapter,
    SequencerKeyKind, StorageError, TenantKeyspace, WriteBatch,
};

use crate::{DocumentEngine, ScopedCollectionEngine};

const FIRST_POSITION: u64 = 1;
// Only the forced upper bound is stored. On restart the previous owner's
// unused positions are indistinguishable from a lost suffix of commits.
const RESERVATION_SIZE: u64 = 64;

#[derive(Default)]
struct Reservation {
    unused: Range<u64>,
    state: ReservationState,
}

#[derive(Default)]
enum ReservationState {
    #[default]
    Ready,
    Pending {
        observed: u64,
        attempted: u64,
    },
    Foreign,
}

impl Reservation {
    fn extension_target(&mut self, reserved: u64) -> Result<u64, SequencerError> {
        if self.unused.start == 0 {
            self.unused = reserved..reserved;
        }
        match self.state {
            ReservationState::Ready if reserved == self.unused.end => {
                Ok(reserved.saturating_add(RESERVATION_SIZE))
            }
            // A lost reply is not proof of a barrier. Re-force this bound
            // without burning another block or skipping the unused tail.
            ReservationState::Pending {
                observed,
                attempted,
            } if reserved == observed || reserved == attempted => Ok(attempted),
            _ => {
                self.state = ReservationState::Foreign;
                Err(SequencerError::InvalidStoredPosition)
            }
        }
    }
}

type Remaining = Arc<AsyncMutex<Reservation>>;

#[derive(Default)]
pub(crate) struct LocalReservations(Mutex<HashMap<TenantScope, Remaining>>);

impl LocalReservations {
    fn for_tenant(&self, tenant: &TenantScope) -> Result<Remaining, SequencerError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| SequencerError::InvalidStoredPosition)?
            .entry(tenant.clone())
            .or_default()
            .clone())
    }
}

// The forced end covers positions that no live request has leased yet.
// Neither a mutation nor a terminal marker can consume that unused tail.
async fn allocation_limit(
    adapter: &dyn KvAdapter,
    keyspace: &TenantKeyspace,
    remaining: Option<&Remaining>,
) -> Result<u64, SequencerError> {
    let key = keyspace.sequencer_key(SequencerKeyKind::Lease);
    let reserved = adapter
        .get(&key)
        .await?
        .as_deref()
        .map(decode_position)
        .transpose()?
        .unwrap_or(FIRST_POSITION);
    if let Some(remaining) = remaining {
        let next = remaining.lock().await.unused.start;
        if next != 0 {
            return Ok(reserved.min(next));
        }
    }
    Ok(reserved)
}

impl ScopedCollectionEngine {
    pub(crate) async fn allocation_limit(&self) -> Result<u64, SequencerError> {
        let remaining = self
            .reservations
            .as_ref()
            .map(|r| r.for_tenant(self.scope().tenant()))
            .transpose()?;
        allocation_limit(self.adapter.as_ref(), &self.keyspace, remaining.as_ref()).await
    }
}

pub(crate) const STATUS_MARKER: &[u8] = b"v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequenceDisposition {
    Committed,
    Aborted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FinalizeOutcome {
    Recorded,
    AlreadyRecorded,
}

/// A durably reserved, half-open range of sequence positions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SequenceLease {
    start: u64,
    end_exclusive: u64,
    next: u64,
}

impl SequenceLease {
    #[must_use]
    pub const fn start(&self) -> u64 {
        self.start
    }

    #[must_use]
    pub const fn end_exclusive(&self) -> u64 {
        self.end_exclusive
    }

    #[must_use]
    pub const fn remaining(&self) -> u64 {
        self.end_exclusive - self.next
    }

    pub fn issue(&mut self) -> Option<u64> {
        if self.next == self.end_exclusive {
            return None;
        }
        let position = self.next;
        self.next += 1;
        Some(position)
    }
}

/// Per-project-environment allocator and terminal gap-status recorder.
#[derive(Clone)]
pub struct EnvironmentSequencer {
    adapter: Arc<dyn KvAdapter>,
    keyspace: TenantKeyspace,
    durability: Durability,
    lease_durability: Durability,
    remaining: Option<Remaining>,
}

impl fmt::Debug for EnvironmentSequencer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EnvironmentSequencer")
            .field("keyspace", &self.keyspace)
            .field("durability", &self.durability)
            .finish_non_exhaustive()
    }
}

impl DocumentEngine {
    pub fn scope_sequencer(
        &self,
        trusted_tenant: &TenantScope,
        requested_tenant: &TenantScope,
        durability: Durability,
    ) -> Result<EnvironmentSequencer, SequencerError> {
        requested_tenant.ensure_matches(trusted_tenant)?;
        // A durable adapter can upgrade even a Memory request to WAL. Only
        // the in-memory test store may issue positions without a barrier.
        let lease_durability = match self.adapter.capabilities().strongest_durability {
            Durability::Sync => Durability::Sync,
            Durability::Memory
                if durability == Durability::Memory && self.reservations.is_none() =>
            {
                Durability::Memory
            }
            _ => return Err(SequencerError::UnsupportedDurability(Durability::Sync)),
        };
        let keyspace = TenantKeyspace::new(
            trusted_tenant.project_id().as_str().as_bytes(),
            trusted_tenant.environment_id().as_str().as_bytes(),
        )?;
        let remaining = self
            .reservations
            .as_ref()
            .map(|r| r.for_tenant(trusted_tenant))
            .transpose()?;
        Ok(EnvironmentSequencer {
            adapter: Arc::clone(&self.adapter),
            keyspace,
            durability,
            lease_durability,
            remaining,
        })
    }
}

impl EnvironmentSequencer {
    pub async fn lease(&self, size: NonZeroU64) -> Result<SequenceLease, SequencerError> {
        // Serialize only this environment's allocations. Never wait for a
        // storage operation while holding the map lock or while mutating a
        // document. A live gap is still closed only by its owning writer.
        let mut remaining = match &self.remaining {
            Some(range) => Some(range.lock().await),
            None => None,
        };
        if let Some(range) = &mut remaining
            && matches!(range.state, ReservationState::Ready)
            && size.get() <= range.unused.end - range.unused.start
        {
            let start = range.unused.start;
            range.unused.start += size.get();
            return Ok(SequenceLease {
                start,
                end_exclusive: range.unused.start,
                next: start,
            });
        }

        let key = self.keyspace.sequencer_key(SequencerKeyKind::Lease);
        loop {
            let current = self.adapter.get(&key).await?;
            let reserved = current
                .as_deref()
                .map(decode_position)
                .transpose()?
                .unwrap_or(FIRST_POSITION);
            let (start, target) = if let Some(range) = &mut remaining {
                let target = range.extension_target(reserved)?;
                (range.unused.start, target)
            } else {
                (reserved, reserved)
            };
            let end_exclusive = start
                .checked_add(size.get())
                .ok_or(SequencerError::PositionOverflow)?;
            let new_end = end_exclusive.max(target);

            let condition = match &current {
                Some(value) => KeyCondition::ValueEquals {
                    key: key.clone(),
                    value: value.clone(),
                },
                None => KeyCondition::Missing { key: key.clone() },
            };
            let mut batch = WriteBatch::new();
            batch.put(&key, new_end.to_be_bytes());
            if let Some(range) = &mut remaining {
                // Install before awaiting, so an error or cancellation leaves
                // exactly the two possible values of this particular attempt.
                range.state = ReservationState::Pending {
                    observed: reserved,
                    attempted: new_end,
                };
            }
            let result = self
                .adapter
                .compare_and_write(AtomicWrite {
                    conditions: vec![condition],
                    batch,
                    // Even an exact WAL lease can escape in a checkpoint.
                    durability: self.lease_durability,
                })
                .await?;
            if let Some(range) = &mut remaining {
                if result != CompareAndWriteResult::Applied {
                    // A definite conflict under the single-owner lock is
                    // foreign, even if it installed our proposed number.
                    range.state = ReservationState::Foreign;
                    return Err(SequencerError::InvalidStoredPosition);
                }
                range.unused = end_exclusive..new_end;
                range.state = ReservationState::Ready;
            }
            if result == CompareAndWriteResult::Applied {
                return Ok(SequenceLease {
                    start,
                    end_exclusive,
                    next: start,
                });
            }
        }
    }

    pub async fn mark_committed(&self, position: u64) -> Result<FinalizeOutcome, SequencerError> {
        self.finalize(position, SequenceDisposition::Committed)
            .await
    }

    pub async fn mark_aborted(&self, position: u64) -> Result<FinalizeOutcome, SequencerError> {
        self.finalize(position, SequenceDisposition::Aborted).await
    }

    pub async fn abort_remaining(&self, lease: &mut SequenceLease) -> Result<(), SequencerError> {
        while let Some(position) = lease.issue() {
            self.mark_aborted(position).await?;
        }
        Ok(())
    }

    pub async fn disposition(
        &self,
        position: u64,
    ) -> Result<Option<SequenceDisposition>, SequencerError> {
        validate_position(position)?;
        let committed_key = self
            .keyspace
            .sequencer_position_key(SequencerKeyKind::Committed, position);
        let aborted_key = self
            .keyspace
            .sequencer_position_key(SequencerKeyKind::Aborted, position);
        let snapshot = self.adapter.snapshot().await?;
        let committed = snapshot.get(&committed_key).await?.is_some();
        let aborted = snapshot.get(&aborted_key).await?.is_some();
        match (committed, aborted) {
            (true, false) => Ok(Some(SequenceDisposition::Committed)),
            (false, true) => Ok(Some(SequenceDisposition::Aborted)),
            (false, false) => Ok(None),
            (true, true) => Err(SequencerError::CorruptDisposition(position)),
        }
    }

    pub async fn committed_high_water(&self) -> Result<u64, SequencerError> {
        let key = self.keyspace.sequencer_key(SequencerKeyKind::HighWater);
        self.adapter
            .get(&key)
            .await?
            .as_deref()
            .map(decode_high_water)
            .transpose()
            .map(Option::unwrap_or_default)
    }

    /// Recovers and advances visibility across the longest contiguous prefix
    /// whose positions are all durably committed or explicitly aborted.
    pub async fn recover_high_water(&self) -> Result<u64, SequencerError> {
        let high_water_key = self.keyspace.sequencer_key(SequencerKeyKind::HighWater);
        loop {
            let stored = self.adapter.get(&high_water_key).await?;
            let current = stored
                .as_deref()
                .map(decode_high_water)
                .transpose()?
                .unwrap_or_default();
            let lease_next = self.next_unallocated_position().await?;
            let highest_allocated = lease_next.saturating_sub(1);
            if current > highest_allocated {
                return Err(SequencerError::HighWaterBeyondAllocation {
                    high_water: current,
                    highest_allocated,
                });
            }

            let mut advanced = current;
            while advanced < highest_allocated {
                let candidate = advanced + 1;
                if self.disposition(candidate).await?.is_none() {
                    break;
                }
                advanced = candidate;
            }
            if advanced == current {
                return Ok(current);
            }

            let condition = match &stored {
                Some(value) => KeyCondition::ValueEquals {
                    key: high_water_key.clone(),
                    value: value.clone(),
                },
                None => KeyCondition::Missing {
                    key: high_water_key.clone(),
                },
            };
            let mut batch = WriteBatch::new();
            batch.put(&high_water_key, advanced.to_be_bytes());
            let result = self
                .adapter
                .compare_and_write(AtomicWrite {
                    conditions: vec![condition],
                    batch,
                    durability: self.durability,
                })
                .await?;
            if result == CompareAndWriteResult::Applied {
                return Ok(advanced);
            }
        }
    }

    async fn finalize(
        &self,
        position: u64,
        disposition: SequenceDisposition,
    ) -> Result<FinalizeOutcome, SequencerError> {
        self.require_allocated(position).await?;
        let committed_key = self
            .keyspace
            .sequencer_position_key(SequencerKeyKind::Committed, position);
        let aborted_key = self
            .keyspace
            .sequencer_position_key(SequencerKeyKind::Aborted, position);
        let target_key = match disposition {
            SequenceDisposition::Committed => &committed_key,
            SequenceDisposition::Aborted => &aborted_key,
        };
        let mut batch = WriteBatch::new();
        batch.put(target_key, STATUS_MARKER);
        let result = self
            .adapter
            .compare_and_write(AtomicWrite {
                conditions: vec![
                    KeyCondition::Missing { key: committed_key },
                    KeyCondition::Missing { key: aborted_key },
                ],
                batch,
                durability: self.durability,
            })
            .await?;
        if result == CompareAndWriteResult::Applied {
            return Ok(FinalizeOutcome::Recorded);
        }

        match self.disposition(position).await? {
            Some(actual) if actual == disposition => Ok(FinalizeOutcome::AlreadyRecorded),
            Some(actual) => Err(SequencerError::AlreadyFinalized { position, actual }),
            None => Err(SequencerError::FinalizeRace(position)),
        }
    }

    async fn require_allocated(&self, position: u64) -> Result<(), SequencerError> {
        validate_position(position)?;
        let next = self.next_unallocated_position().await?;
        if position >= next {
            Err(SequencerError::PositionNotAllocated(position))
        } else {
            Ok(())
        }
    }

    async fn next_unallocated_position(&self) -> Result<u64, SequencerError> {
        allocation_limit(
            self.adapter.as_ref(),
            &self.keyspace,
            self.remaining.as_ref(),
        )
        .await
    }
}

#[derive(Debug)]
pub enum SequencerError {
    Scope(ScopeError),
    KeyCodec(KeyCodecError),
    Storage(StorageError),
    UnsupportedDurability(Durability),
    InvalidPosition,
    InvalidStoredPosition,
    PositionOverflow,
    PositionNotAllocated(u64),
    AlreadyFinalized {
        position: u64,
        actual: SequenceDisposition,
    },
    FinalizeRace(u64),
    CorruptDisposition(u64),
    HighWaterBeyondAllocation {
        high_water: u64,
        highest_allocated: u64,
    },
}

impl fmt::Display for SequencerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scope(error) => error.fmt(formatter),
            Self::KeyCodec(error) => error.fmt(formatter),
            Self::Storage(error) => error.fmt(formatter),
            Self::UnsupportedDurability(durability) => {
                write!(
                    formatter,
                    "storage does not support requested durability {durability:?}"
                )
            }
            Self::InvalidPosition => formatter.write_str("sequence positions must be positive"),
            Self::InvalidStoredPosition => {
                formatter.write_str("stored sequence allocator state is malformed")
            }
            Self::PositionOverflow => formatter.write_str("sequence position overflow"),
            Self::PositionNotAllocated(position) => {
                write!(formatter, "sequence position {position} was not allocated")
            }
            Self::AlreadyFinalized { position, actual } => {
                write!(
                    formatter,
                    "sequence position {position} is already {actual:?}"
                )
            }
            Self::FinalizeRace(position) => {
                write!(
                    formatter,
                    "sequence position {position} changed during finalization"
                )
            }
            Self::CorruptDisposition(position) => write!(
                formatter,
                "sequence position {position} is marked both committed and aborted"
            ),
            Self::HighWaterBeyondAllocation {
                high_water,
                highest_allocated,
            } => write!(
                formatter,
                "committed high water {high_water} exceeds highest allocated position {highest_allocated}"
            ),
        }
    }
}

impl Error for SequencerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Scope(error) => Some(error),
            Self::KeyCodec(error) => Some(error),
            Self::Storage(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ScopeError> for SequencerError {
    fn from(error: ScopeError) -> Self {
        Self::Scope(error)
    }
}

impl From<KeyCodecError> for SequencerError {
    fn from(error: KeyCodecError) -> Self {
        Self::KeyCodec(error)
    }
}

impl From<StorageError> for SequencerError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

fn validate_position(position: u64) -> Result<(), SequencerError> {
    if position == 0 {
        Err(SequencerError::InvalidPosition)
    } else {
        Ok(())
    }
}

pub(crate) fn decode_position(bytes: &[u8]) -> Result<u64, SequencerError> {
    let encoded: [u8; 8] = bytes
        .try_into()
        .map_err(|_| SequencerError::InvalidStoredPosition)?;
    let position = u64::from_be_bytes(encoded);
    validate_position(position)?;
    Ok(position)
}

pub(crate) fn decode_high_water(bytes: &[u8]) -> Result<u64, SequencerError> {
    let encoded: [u8; 8] = bytes
        .try_into()
        .map_err(|_| SequencerError::InvalidStoredPosition)?;
    Ok(u64::from_be_bytes(encoded))
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use mako_api::{EnvironmentId, ProjectId};
    use mako_storage::{MemoryAdapter, RocksDbAdapter, RocksDbConfig};
    use tempfile::TempDir;

    use super::*;

    fn tenant() -> TenantScope {
        TenantScope::new(
            ProjectId::parse("prj_abcdefgh").expect("project"),
            EnvironmentId::parse("env_abcdefgh").expect("environment"),
        )
    }

    #[test]
    fn local_writers_share_reservations_without_skipping_live_gaps() {
        let directory = TempDir::new().unwrap();
        let adapter = block_on(RocksDbAdapter::open_recovered(RocksDbConfig::new(
            directory.path().join("data"),
        )))
        .unwrap();
        let engine = DocumentEngine::after_recovery(Arc::new(adapter));
        let scope = tenant();
        let first = engine
            .scope_sequencer(&scope, &scope, Durability::Wal)
            .unwrap();
        block_on(async {
            assert_eq!(first.lease(NonZeroU64::MIN).await.unwrap().start(), 1);
            let reserved = allocation_limit(first.adapter.as_ref(), &first.keyspace, None)
                .await
                .unwrap();
            assert_eq!(reserved, 1 + RESERVATION_SIZE);
            assert_eq!(first.next_unallocated_position().await.unwrap(), 2);
            assert!(matches!(
                first.mark_aborted(2).await,
                Err(SequencerError::PositionNotAllocated(2))
            ));
            let other = TenantScope::new(
                scope.project_id().clone(),
                EnvironmentId::parse("env_ijklmnop").unwrap(),
            );
            let independent = engine
                .scope_sequencer(&other, &other, Durability::Wal)
                .unwrap();
            assert_eq!(independent.lease(NonZeroU64::MIN).await.unwrap().start(), 1);
            let second = engine
                .scope_sequencer(&scope, &scope, Durability::Wal)
                .unwrap();
            assert_eq!(second.lease(NonZeroU64::MIN).await.unwrap().start(), 2);
            assert_eq!(
                allocation_limit(second.adapter.as_ref(), &second.keyspace, None)
                    .await
                    .unwrap(),
                reserved
            );
            assert_eq!(second.next_unallocated_position().await.unwrap(), 3);
            second.mark_committed(2).await.unwrap();
            assert_eq!(second.recover_high_water().await.unwrap(), 0);
            first.mark_aborted(1).await.unwrap();
            assert_eq!(first.recover_high_water().await.unwrap(), 2);
        });

        let sizes = [1, RESERVATION_SIZE - 2, 3, RESERVATION_SIZE * 2];
        let barrier = std::sync::Barrier::new(sizes.len());
        let mut leases = std::thread::scope(|threads| {
            let workers: Vec<_> = sizes
                .into_iter()
                .map(|size| {
                    let owner = engine.clone();
                    let barrier = &barrier;
                    let scope = &scope;
                    threads.spawn(move || {
                        let writer = owner
                            .scope_sequencer(scope, scope, Durability::Wal)
                            .unwrap();
                        barrier.wait();
                        let lease = block_on(writer.lease(NonZeroU64::new(size).unwrap())).unwrap();
                        assert_eq!(lease.remaining(), size);
                        lease
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        leases.sort_by_key(SequenceLease::start);
        let mut next = 3;
        for lease in leases {
            assert_eq!(lease.start(), next);
            next = lease.end_exclusive();
        }
        let end = block_on(allocation_limit(
            first.adapter.as_ref(),
            &first.keyspace,
            None,
        ))
        .unwrap();
        assert_eq!(block_on(first.next_unallocated_position()).unwrap(), next);
        assert!((next..next + RESERVATION_SIZE).contains(&end));
        assert_eq!(block_on(first.recover_high_water()).unwrap(), 2);
    }

    #[test]
    fn concurrent_rocksdb_leases_and_finalization_remain_available() {
        let directory = TempDir::new().expect("temporary directory");
        let adapter = Arc::new(
            RocksDbAdapter::open(RocksDbConfig::new(directory.path().join("sequencer")))
                .expect("open"),
        );
        let engine = DocumentEngine::new(adapter);
        let tenant = tenant();
        let sequencer = engine
            .scope_sequencer(&tenant, &tenant, Durability::Sync)
            .expect("scope");
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let sequencer = sequencer.clone();
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    block_on(async {
                        let mut positions = Vec::new();
                        for _ in 0..32 {
                            let mut lease =
                                sequencer.lease(NonZeroU64::new(1).expect("one")).await?;
                            let position = lease.issue().expect("position");
                            sequencer.mark_committed(position).await?;
                            sequencer.recover_high_water().await?;
                            positions.push(position);
                        }
                        Ok::<_, SequencerError>(positions)
                    })
                })
            })
            .collect();
        let mut positions: Vec<_> = workers
            .into_iter()
            .flat_map(|worker| {
                worker
                    .join()
                    .expect("thread")
                    .expect("sequencer remains available")
            })
            .collect();
        positions.sort_unstable();
        assert_eq!(positions, (1..=256).collect::<Vec<_>>());
        assert_eq!(
            block_on(sequencer.recover_high_water()).expect("final high water"),
            256
        );
    }

    #[test]
    fn concurrent_leases_are_disjoint_and_terminal_status_is_idempotent() {
        block_on(async {
            let adapter = Arc::new(MemoryAdapter::new());
            let engine = DocumentEngine::new(adapter);
            let tenant = tenant();
            let first = engine
                .scope_sequencer(&tenant, &tenant, Durability::Memory)
                .expect("sequencer");
            let second = first.clone();

            let (left, right) = futures::join!(
                first.lease(NonZeroU64::new(4).expect("non-zero")),
                second.lease(NonZeroU64::new(3).expect("non-zero"))
            );
            let left = left.expect("left lease");
            let right = right.expect("right lease");
            assert!(left.end_exclusive() <= right.start() || right.end_exclusive() <= left.start());

            let position = left.start();
            assert_eq!(
                first.mark_committed(position).await.expect("commit"),
                FinalizeOutcome::Recorded
            );
            assert_eq!(
                first.mark_committed(position).await.expect("repeat commit"),
                FinalizeOutcome::AlreadyRecorded
            );
            assert!(matches!(
                first.mark_aborted(position).await,
                Err(SequencerError::AlreadyFinalized {
                    actual: SequenceDisposition::Committed,
                    ..
                })
            ));
        });
    }

    #[test]
    fn leases_and_gap_markers_survive_a_rocksdb_restart() {
        let directory = TempDir::new().expect("temporary directory");
        let path = directory.path().join("sequencer.rocksdb");
        let tenant = tenant();

        block_on(async {
            let adapter =
                Arc::new(RocksDbAdapter::open(RocksDbConfig::new(&path)).expect("open RocksDB"));
            let engine = DocumentEngine::new(adapter);
            let sequencer = engine
                .scope_sequencer(&tenant, &tenant, Durability::Sync)
                .expect("sequencer");
            let mut lease = sequencer
                .lease(NonZeroU64::new(3).expect("non-zero"))
                .await
                .expect("lease");
            assert_eq!(lease.issue(), Some(1));
            sequencer.mark_committed(1).await.expect("commit marker");
            assert_eq!(lease.issue(), Some(2));
            sequencer.mark_aborted(2).await.expect("abort marker");
        });

        block_on(async {
            let adapter =
                Arc::new(RocksDbAdapter::open(RocksDbConfig::new(&path)).expect("reopen RocksDB"));
            let engine = DocumentEngine::new(adapter);
            let sequencer = engine
                .scope_sequencer(&tenant, &tenant, Durability::Sync)
                .expect("sequencer");

            assert_eq!(
                sequencer.disposition(1).await.expect("position 1"),
                Some(SequenceDisposition::Committed)
            );
            assert_eq!(
                sequencer.disposition(2).await.expect("position 2"),
                Some(SequenceDisposition::Aborted)
            );
            assert_eq!(sequencer.disposition(3).await.expect("position 3"), None);
            let next = sequencer
                .lease(NonZeroU64::new(2).expect("non-zero"))
                .await
                .expect("next lease");
            assert_eq!(next.start(), 4);
            assert_eq!(next.end_exclusive(), 6);
        });
    }

    #[test]
    fn unallocated_positions_and_cross_tenant_scope_are_rejected() {
        block_on(async {
            let adapter = Arc::new(MemoryAdapter::new());
            let engine = DocumentEngine::new(adapter);
            let trusted = tenant();
            let other = TenantScope::new(
                ProjectId::parse("prj_ijklmnop").expect("project"),
                EnvironmentId::parse("env_abcdefgh").expect("environment"),
            );
            assert!(matches!(
                engine.scope_sequencer(&trusted, &other, Durability::Memory),
                Err(SequencerError::Scope(ScopeError::TenantMismatch))
            ));

            let sequencer = engine
                .scope_sequencer(&trusted, &trusted, Durability::Memory)
                .expect("sequencer");
            assert!(matches!(
                sequencer.mark_committed(1).await,
                Err(SequencerError::PositionNotAllocated(1))
            ));
        });
    }

    #[test]
    fn high_water_stops_at_unresolved_gaps_and_recovers_after_restart() {
        let directory = TempDir::new().expect("temporary directory");
        let path = directory.path().join("high-water.rocksdb");
        let tenant = tenant();

        block_on(async {
            let adapter =
                Arc::new(RocksDbAdapter::open(RocksDbConfig::new(&path)).expect("open RocksDB"));
            let engine = DocumentEngine::new(adapter);
            let sequencer = engine
                .scope_sequencer(&tenant, &tenant, Durability::Sync)
                .expect("sequencer");
            let lease = sequencer
                .lease(NonZeroU64::new(5).expect("non-zero"))
                .await
                .expect("lease");
            assert_eq!((lease.start(), lease.end_exclusive()), (1, 6));

            sequencer.mark_committed(1).await.expect("position 1");
            sequencer.mark_committed(3).await.expect("position 3");
            sequencer.mark_aborted(4).await.expect("position 4");
            assert_eq!(sequencer.recover_high_water().await.expect("advance"), 1);
            assert_eq!(sequencer.committed_high_water().await.expect("read"), 1);

            sequencer.mark_aborted(2).await.expect("position 2");
            assert_eq!(sequencer.recover_high_water().await.expect("advance"), 4);
        });

        block_on(async {
            let adapter =
                Arc::new(RocksDbAdapter::open(RocksDbConfig::new(&path)).expect("reopen RocksDB"));
            let engine = DocumentEngine::new(adapter);
            let sequencer = engine
                .scope_sequencer(&tenant, &tenant, Durability::Sync)
                .expect("sequencer");

            assert_eq!(sequencer.recover_high_water().await.expect("recover"), 4);
            sequencer.mark_committed(5).await.expect("position 5");
            assert_eq!(sequencer.recover_high_water().await.expect("advance"), 5);
            assert_eq!(sequencer.committed_high_water().await.expect("read"), 5);
        });
    }
}
