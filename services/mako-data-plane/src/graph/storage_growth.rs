//! Exercise the service's real graph, document codec, adapter and engine.
//! Overwrite current documents only. Normal mutation requests intentionally
//! add new revision, change-feed and idempotency keys with separate lifetimes.
use super::test_support::{config_for, tenant};
use super::{DataPlaneGraph, DeploymentEnvironment, Durability, ReadinessProbe, block_on};
use base64::{Engine, engine::general_purpose::STANDARD};
use mako_api::{CollectionId, CollectionScope};
use mako_config::{ConfigLoader, ReplicaPeerSettings, ReplicationSettings};
use mako_documents::{
    CanonicalDocument, CommitPosition, DocumentId, RevisionToken, SchemaVersion,
    ScopedCollectionEngine,
};
use mako_storage::{KvAdapter, StorageErrorKind, WriteBatch, WriteOperation};
use rand_core::{OsRng, RngCore};
use std::{
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

const CHECKPOINT: u64 = 512 * 1024;
const DOCUMENTS: u64 = 4;
const MAX_UNKNOWN_COMMITS: u64 = 3;
const HISTORY_WINDOW: Duration = Duration::from_secs(1);
const ROUND_PAUSE: Duration = HISTORY_WINDOW;
// The leader polls to advance the cutoff and each replica polls to install it.
// Budget both ticks plus the window at our maximum write rate. This includes
// the current batch in memory. A merge also keeps one version per key at or
// before the cutoff, then up to one more L0 file can await the next merge.
const CUTOFF_INTERVAL: Duration = Duration::from_secs(1);
const L0_TRIGGER: u64 = 2;
const RECENT_ROUNDS: u64 =
    (HISTORY_WINDOW.as_secs() + 2 * CUTOFF_INTERVAL.as_secs()).div_ceil(ROUND_PAUSE.as_secs());
const PEAK_ROUNDS: u64 = 1 + RECENT_ROUNDS + (L0_TRIGGER - 1);
// Each half must write twice the peak so its low points and mean can be
// tested against half the new data even when a follower lags by a tick.
const ROUNDS: u64 = 4 * PEAK_ROUNDS;
const ROUTING_TIMEOUT: Duration = Duration::from_secs(60);
// Allow for slow disk syncs without changing the number of overwrites.
const WORKLOAD_TIMEOUT: Duration = Duration::from_secs(180);

#[test]
fn overwrites_bound_rows_and_log_on_one_server() {
    exercise(1);
}

#[test]
fn overwrites_bound_rows_and_log_on_three_servers() {
    exercise(3);
}

fn collection(graph: &DataPlaneGraph) -> ScopedCollectionEngine {
    graph
        .document_engine()
        .scope_collection(
            &tenant(),
            CollectionScope::new(tenant(), CollectionId::parse("growth").unwrap()),
        )
        .unwrap()
}

fn document(index: u64, round: u64) -> CanonicalDocument {
    // A distinct payload for each version prevents compression from hiding
    // a growing set of obsolete rows. Four encoded values total about
    // 726 KiB, enough to cross the checkpoint threshold in every round.
    let mut bytes = vec![0; 136 * 1024];
    blake3::Hasher::new()
        .update(&index.to_le_bytes())
        .update(&round.to_le_bytes())
        .finalize_xof()
        .fill(&mut bytes);
    CanonicalDocument::new(
        DocumentId::parse(format!("row{index}")).unwrap(),
        SchemaVersion::new(1).unwrap(),
        RevisionToken::parse(format!("rev{round}")).unwrap(),
        CommitPosition::new(round).unwrap(),
        false,
        serde_json::json!({"payload": STANDARD.encode(bytes)}),
    )
    .unwrap()
}

#[derive(Debug)]
struct Sample {
    rounds: u64,
    written: u64,
    versions: u64,
    row_bytes: u64,
    log_bytes: u64,
    checkpoint: u64,
}

fn sample(graph: &DataPlaneGraph, rounds: u64, written: u64, started: Instant) -> Sample {
    let storage = graph.storage.adapter();
    loop {
        let rows = storage.health_signals().unwrap();
        let log = storage.replica_status().unwrap().unwrap();
        assert!(log.healthy, "{log:?}");
        assert_eq!(log.checkpoint_bytes, CHECKPOINT);
        assert_eq!(log.checkpoint_error, None);
        assert!(
            log.retained_log_bytes <= log.hard_log_limit_bytes,
            "{log:?}"
        );
        assert!(
            started.elapsed() < WORKLOAD_TIMEOUT,
            "round {rounds}: {log:?}"
        );
        // Wait only for operations in flight, never for a particular size.
        if log.checkpointing || rows.running_flushes > 0 || rows.running_compactions > 0 {
            thread::sleep(Duration::from_millis(30));
            continue;
        }
        return Sample {
            rounds,
            written,
            versions: rows.estimated_row_versions,
            row_bytes: rows.live_row_sst_bytes + rows.row_memtable_bytes,
            log_bytes: log.retained_log_bytes,
            checkpoint: log.checkpoint_index,
        };
    }
}

fn leader(graphs: &[DataPlaneGraph], deadline: Instant) -> &DataPlaneGraph {
    loop {
        assert!(Instant::now() < deadline, "no recovered leader in time");
        if let Some(graph) = graphs.iter().find(|g| g.accepts_requests()) {
            return graph;
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn batch_matches(current: &dyn KvAdapter, batch: &WriteBatch) -> bool {
    let mut matches = true;
    for operation in batch.operations() {
        let WriteOperation::Put { key, value } = operation else {
            panic!("growth batches must contain only overwrites");
        };
        // Read every document even if an earlier one differed.
        matches &= block_on(current.get(key)).unwrap().as_ref() == Some(value);
    }
    matches
}

fn overwrite<'a>(
    round: u64,
    batch: &WriteBatch,
    durability: Durability,
    unknowns: &mut u64,
    leader: impl Fn() -> &'a dyn KvAdapter,
) {
    let mut rewriting = false;
    loop {
        match block_on(leader().write(batch.clone(), durability)) {
            Ok(()) => {
                if rewriting {
                    assert!(
                        batch_matches(leader(), batch),
                        "round {round} after rewrite"
                    );
                }
                return;
            }
            Err(error) if error.kind == StorageErrorKind::UnknownCommit => {
                *unknowns += 1;
                assert!(
                    *unknowns <= MAX_UNKNOWN_COMMITS,
                    "round {round}: too many unknown commits ({unknowns}): {error}"
                );
                // This test has one writer and only replaces fixed values.
                // Recheck on the serving leader before repeating those puts.
                if batch_matches(leader(), batch) {
                    return;
                }
                rewriting = true;
            }
            Err(error)
                if error.retryable
                    && (error.operation == "replica_authority"
                        || error.kind == StorageErrorKind::Conflict) =>
            {
                eprintln!("rerouting batch {round} after {error}");
            }
            Err(error) => panic!("overwrite failed: {error}"),
        }
    }
}

#[test]
fn unknown_commit_rewrites_only_if_the_round_is_missing() {
    use mako_storage::{FailurePoint, MemoryAdapter, SnapshotId, StorageError};

    // Only the fourth value differs, so checking a prefix cannot suffice.
    let mut seed = WriteBatch::new();
    let mut batch = WriteBatch::new();
    for index in 0..DOCUMENTS {
        seed.put(index.to_le_bytes(), [u8::from(index + 1 < DOCUMENTS)]);
        batch.put(index.to_le_bytes(), [1]);
    }
    for point in [FailurePoint::BeforeCommit, FailurePoint::AfterCommit] {
        let storage = MemoryAdapter::new();
        block_on(storage.write(seed.clone(), Durability::Memory)).unwrap();
        let lost_reply = StorageError::new(
            StorageErrorKind::UnknownCommit,
            "transaction_commit",
            false,
            "lost reply",
        );
        storage.fail_next(point, lost_reply).unwrap();
        let mut unknowns = 0;
        overwrite(1, &batch, Durability::Memory, &mut unknowns, || &storage);
        assert_eq!(unknowns, 1);
        for index in 0..DOCUMENTS {
            assert_eq!(
                block_on(storage.get(&index.to_le_bytes())).unwrap(),
                Some(vec![1])
            );
        }
        // The memory adapter advances its version once per applied batch.
        assert_eq!(block_on(storage.snapshot()).unwrap().id(), SnapshotId(2));
    }
}

fn exercise(servers: usize) {
    let root = tempfile::tempdir().unwrap();
    let cleanup = ConfigLoader::from_environment([
        (
            "MAKO_ROCKSDB_HISTORY_WINDOW_SECONDS",
            HISTORY_WINDOW.as_secs().to_string().as_str(),
        ),
        ("MAKO_ROCKSDB_MAX_SNAPSHOT_AGE_SECONDS", "5"),
        ("MAKO_ROCKSDB_CHECKPOINT_BYTES", &CHECKPOINT.to_string()),
    ])
    .rocksdb_cleanup()
    .unwrap();
    let group_id = OsRng.next_u64().max(1);
    let start = 10000 + (group_id % 15000) as u16;
    let sockets: Vec<_> = (start..32000)
        .filter_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
        .take(if servers == 1 { 0 } else { servers * 2 })
        .collect();
    let peers: Vec<_> = sockets
        .chunks_exact(2)
        .enumerate()
        .map(|(i, sockets)| ReplicaPeerSettings {
            id: i as u16 + 1,
            raft_address: sockets[0].local_addr().unwrap(),
            transaction_address: sockets[1].local_addr().unwrap(),
        })
        .collect();
    assert_eq!(peers.len(), if servers == 1 { 0 } else { servers });
    drop(sockets);
    let open = |id: usize| {
        let mut config = config_for(
            &root.path().join(id.to_string()),
            DeploymentEnvironment::Local,
        );
        config.rocksdb.cleanup = cleanup;
        config.rocksdb.replication = (servers > 1).then(|| ReplicationSettings {
            admin_socket: None,
            group_id,
            replica_id: id as u16,
            initial_voters: (1..=servers as u16).collect(),
            peers: peers.clone(),
        });
        DataPlaneGraph::open(&config).unwrap()
    };
    // Start the voters together so that one slow open cannot hold up its peers.
    let graphs: Vec<_> = thread::scope(|scope| {
        let opening: Vec<_> = (1..=servers)
            .map(|id| scope.spawn(move || open(id)))
            .collect();
        opening
            .into_iter()
            .map(|task| task.join().unwrap())
            .collect()
    });

    let documents = collection(leader(&graphs, Instant::now() + ROUTING_TIMEOUT));
    let mut samples: Vec<Vec<Sample>> = (0..servers).map(|_| vec![]).collect();
    let mut written = 0;
    let mut unknowns = 0;
    let started = Instant::now();
    for rounds in 1..=ROUNDS {
        let before = written;
        let mut batch = WriteBatch::new();
        for index in 0..DOCUMENTS {
            let row = document(index, rounds);
            let key = documents.document_key(row.primary_key()).unwrap();
            let value = row.encode().unwrap();
            written += value.len() as u64;
            batch.put(key, value);
        }
        // All routing, including readback and any rewrite, shares one deadline.
        let deadline = (Instant::now() + ROUTING_TIMEOUT).min(started + WORKLOAD_TIMEOUT);
        overwrite(rounds, &batch, Durability::Sync, &mut unknowns, || {
            leader(&graphs, deadline).storage_adapter().as_ref()
        });
        assert!(Instant::now() < deadline, "round {rounds} timed out");
        // Give the collector a full history window without an active writer.
        thread::sleep(ROUND_PAUSE);
        for (i, graph) in graphs.iter().enumerate() {
            let observation = sample(graph, rounds, written, started);
            eprintln!(
                "growth servers={servers} server={} elapsed={:.2?} {observation:?}",
                i + 1,
                started.elapsed()
            );
            assert!(
                (DOCUMENTS..=PEAK_ROUNDS * DOCUMENTS).contains(&observation.versions),
                "expected one to {PEAK_ROUNDS} rounds of row versions: {observation:?}"
            );
            // Allow less than one extra encoded batch for memtable allocation
            // and SST overhead. Encoded batches never shrink in this workload.
            assert!(
                observation.row_bytes > 0
                    && observation.row_bytes < (PEAK_ROUNDS + 1) * (written - before),
                "retained row bytes exceed the storage budget: {observation:?}"
            );
            assert!(
                observation.log_bytes <= 2 * CHECKPOINT,
                "retained log exceeds two checkpoint intervals: {observation:?}"
            );
            samples[i].push(observation);
        }
    }

    eprintln!("growth servers={servers} resolved_unknown_commits={unknowns}");
    drop(documents);
    let current = leader(&graphs, Instant::now() + ROUTING_TIMEOUT);
    let documents = collection(current);
    assert_eq!(
        block_on(
            current
                .storage_adapter()
                .count_keys(documents.documents_range().unwrap())
        )
        .unwrap(),
        DOCUMENTS
    );
    for index in 0..DOCUMENTS {
        let expected = document(index, ROUNDS);
        let actual = block_on(documents.get_document(expected.primary_key())).unwrap();
        assert_eq!(actual.as_ref(), Some(&expected));
    }
    drop(documents);
    for graph in graphs {
        block_on(graph.shutdown()).unwrap();
    }
    for measurements in samples {
        assert_bounded(&measurements);
    }
}

fn assert_bounded(measurements: &[Sample]) {
    assert_eq!(measurements.len() as u64, ROUNDS);
    let (early, late) = measurements.split_at(measurements.len() / 2);
    let mid = early.last().unwrap();
    let end = late.last().unwrap();
    let added = end.written - mid.written;
    let versions = (end.rounds - mid.rounds) * DOCUMENTS;
    assert!(added >= 4 * CHECKPOINT, "{measurements:?}");
    assert!(
        mid.checkpoint > 0 && end.checkpoint > mid.checkpoint,
        "{measurements:?}"
    );
    // Compare peaks over equal work. Even the largest transient must
    // stay below the amount added in the second half.
    let peak_versions = |half: &[Sample]| half.iter().map(|m| m.versions).max().unwrap();
    let peak_bytes = |half: &[Sample]| half.iter().map(|m| m.row_bytes).max().unwrap();
    assert!(
        peak_versions(late) < versions.min(2 * peak_versions(early)),
        "{measurements:?}"
    );
    assert!(
        peak_bytes(late) < added.min(2 * peak_bytes(early)),
        "{measurements:?}"
    );
    // Two overlapping level-zero files can trigger compaction. In every
    // four writes (two such pairs), the low point must be below half
    // the additional data, with both bounds met by the same sample.
    for window in late.windows(2 * L0_TRIGGER as usize) {
        let low = window.iter().min_by_key(|m| m.row_bytes).unwrap();
        assert!(low.versions * 2 < versions, "{measurements:?}");
        assert!(low.row_bytes * 2 < added, "{measurements:?}");
    }
    // Count every sample, including peaks, in the same bound on the mean.
    for (retained, growth) in [
        (late.iter().map(|m| m.versions).sum::<u64>(), versions),
        (late.iter().map(|m| m.row_bytes).sum::<u64>(), added),
    ] {
        assert!(
            2 * retained < growth * late.len() as u64,
            "{measurements:?}"
        );
    }
}
