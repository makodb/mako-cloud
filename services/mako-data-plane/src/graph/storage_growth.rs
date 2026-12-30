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
use mako_storage::{StorageErrorKind, WriteBatch};
use rand_core::{OsRng, RngCore};
use std::{
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

const CHECKPOINT: u64 = 512 * 1024;
const DOCUMENTS: u64 = 4;
const DURATION: Duration = Duration::from_secs(60);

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
    // a growing set of obsolete rows.
    let mut bytes = [0; 24 * 1024];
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

fn sample(graph: &DataPlaneGraph, rounds: u64, written: u64) -> Sample {
    let storage = graph.storage.adapter();
    let rows = storage.health_signals().unwrap();
    let log = storage.replica_status().unwrap().unwrap();
    assert!(log.healthy, "{log:?}");
    assert_eq!(log.checkpoint_bytes, CHECKPOINT);
    assert_eq!(log.checkpoint_error, None);
    assert!(
        log.retained_log_bytes <= log.hard_log_limit_bytes,
        "{log:?}"
    );
    Sample {
        rounds,
        written,
        versions: rows.estimated_row_versions,
        row_bytes: rows.live_row_sst_bytes + rows.row_memtable_bytes,
        log_bytes: log.retained_log_bytes,
        checkpoint: log.checkpoint_index,
    }
}

fn leader(graphs: &[DataPlaneGraph]) -> &DataPlaneGraph {
    let election = Instant::now();
    loop {
        if let Some(graph) = graphs.iter().find(|g| g.accepts_requests()) {
            return graph;
        }
        assert!(election.elapsed() < DURATION, "no recovered leader");
        thread::sleep(Duration::from_millis(40));
    }
}

fn exercise(servers: usize) {
    let root = tempfile::tempdir().unwrap();
    let cleanup = ConfigLoader::from_environment([
        ("MAKO_ROCKSDB_HISTORY_WINDOW_SECONDS", "1"),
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
    let graphs: Vec<_> = (1..=servers)
        .map(|id| {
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
        })
        .collect();

    let documents = collection(leader(&graphs));
    let mut samples: Vec<Vec<Sample>> = (0..servers).map(|_| vec![]).collect();
    let mut written = 0;
    let mut rounds = 0;
    let mut next = Duration::from_secs(5);
    let started = Instant::now();
    loop {
        rounds += 1;
        let mut batch = WriteBatch::new();
        for index in 0..DOCUMENTS {
            let row = document(index, rounds);
            let key = documents.document_key(row.primary_key()).unwrap();
            let value = row.encode().unwrap();
            written += value.len() as u64;
            batch.put(key, value);
        }
        // Recheck routing on a pre-transaction refusal or a definite abort
        // during a change of leader. Never replay an uncertain write.
        let routed = Instant::now();
        loop {
            let current = leader(&graphs);
            match block_on(
                current
                    .storage_adapter()
                    .write(batch.clone(), Durability::Sync),
            ) {
                Ok(()) => break,
                Err(error)
                    if error.retryable
                        && (error.operation == "replica_authority"
                            || error.kind == StorageErrorKind::Conflict) =>
                {
                    assert!(routed.elapsed() < DURATION, "{error}");
                    eprintln!("rerouting batch {rounds} after {error}");
                }
                Err(error) => panic!("overwrite failed: {error}"),
            }
        }
        let elapsed = started.elapsed();
        if elapsed >= next || elapsed >= DURATION {
            for (i, graph) in graphs.iter().enumerate() {
                let observation = sample(graph, rounds, written);
                eprintln!(
                    "growth servers={servers} server={} elapsed={elapsed:.2?} {observation:?}",
                    i + 1
                );
                samples[i].push(observation);
            }
            next += Duration::from_secs(5);
        }
        if elapsed >= DURATION {
            break;
        }
        thread::sleep(Duration::from_millis(40));
    }

    drop(documents);
    let current = leader(&graphs);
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
        let expected = document(index, rounds);
        let actual = block_on(documents.get_document(expected.primary_key())).unwrap();
        assert_eq!(actual.as_ref(), Some(&expected));
    }
    drop(documents);
    for graph in graphs {
        block_on(graph.shutdown()).unwrap();
    }
    for measurements in samples {
        assert!(measurements.len() >= 10, "{measurements:?}");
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
        // The entire retained working set stays smaller than half the
        // additional data written in just the second half of the run.
        for m in late {
            assert!(
                m.versions >= DOCUMENTS && m.versions * 2 < versions,
                "{measurements:?}"
            );
            assert!(
                m.row_bytes > 0 && m.row_bytes * 2 < added,
                "{measurements:?}"
            );
            assert!(m.log_bytes <= 2 * CHECKPOINT, "{measurements:?}");
        }
    }
}
