//! Exercise the real production journal. The client state is outside the
//! killed writer's volume, just as it is on an offline device.
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::symlink, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use futures::executor::block_on;
use mako_documents::{MutationError, SequenceDisposition};
use mako_storage::{
    ProductionRocksDb, ProductionRocksDbConfig, ProductionVolumeIdentity,
    provision_production_volume,
};
use mako_sync::{OpaqueCheckpoint, OpaqueStreamCursor, PullResponse, PushOutcome};
use serde::{Deserialize, Serialize};

use super::*;

const WRITER: &str = "MAKO_TEST_POWER_WRITER";
const INSTALL: &str = "MAKO_TEST_POWER_INSTALL";

#[derive(Serialize, Deserialize)]
struct Saved {
    previous: u64,
    reserved: u64,
    first_commit: u64,
    second_ack: u64,
    installed: Option<u64>,
    last_ack: u64,
    pull: PullResponse,
    live: OpaqueCheckpoint,
    cursor: OpaqueStreamCursor,
}

fn identity() -> ProductionVolumeIdentity {
    ProductionVolumeIdentity::new("mako-data-plane", "power-cut-test").unwrap()
}

async fn open(path: &Path) -> Fixture {
    let storage = ProductionRocksDb::open(ProductionRocksDbConfig {
        cleanup: None,
        replication: None,
        database_path: path.into(),
        identity: identity(),
        maximum_batch_operations: NonZeroUsize::new(16).unwrap(),
        maximum_scan_items: NonZeroUsize::new(8).unwrap(),
        transaction_lock_timeout: Duration::from_secs(1),
        transaction_expiration: Duration::from_secs(5),
        disk_warning_free_bytes: 2,
        disk_critical_free_bytes: 1,
    })
    .await
    .unwrap();
    assert!(storage.readiness().is_ready());
    Fixture::with_engine(
        DocumentEngine::after_recovery(Arc::new(storage.adapter().clone())),
        Durability::Wal,
    )
}

async fn push(f: &Fixture, id: &str, value: i64, assumed: Option<Value>) -> PushOutcome {
    PushService::new(&f.collection, &f.sequencer, &f.validator, Durability::Wal)
        .push(&f.blue_context, &PushRequest {
            schema_version: 1,
            rows: vec![PushRow {
                mutation_id: format!("power-mutation-{id}-{value}"),
                assumed_master_state: assumed,
                new_document_state: json!({"id": id, "team": "blue", "value": value, "_deleted": false}),
            }],
        }, &AllowAll, &AllowAll)
        .await.unwrap().outcomes.remove(0)
}

async fn pull(
    f: &Fixture,
    checkpoint: Option<OpaqueCheckpoint>,
    batch_size: usize,
) -> PullResponse {
    let key = ReplicationTokenKey::from_bytes([13; 32]);
    PullService::new(
        &f.collection,
        ReplicationTokenCodec::new(&key),
        SchemaVersion::new(1).unwrap(),
    )
    .pull_authorized(
        &f.blue_context,
        &PullRequest {
            checkpoint,
            schema_version: 1,
            batch_size,
            filter: None,
        },
        &AllowAll,
    )
    .await
    .unwrap()
}

async fn live<'a>(
    f: &'a Fixture,
    key: &'a ReplicationTokenKey,
    checkpoint: Option<OpaqueCheckpoint>,
    cursor: Option<OpaqueStreamCursor>,
) -> LiveStreamSession<'a> {
    LiveStreamSession::open(
        &f.collection,
        ReplicationTokenCodec::new(key),
        f.blue_context.clone(),
        &AllowAll,
        SchemaVersion::new(1).unwrap(),
        &LiveStreamRequest {
            schema_version: 1,
            checkpoint,
            cursor,
            filter: None,
        },
        LiveStreamLimits::new(NonZeroUsize::new(8).unwrap(), NonZeroUsize::new(4).unwrap()),
    )
    .await
    .unwrap()
}

fn last_wal(path: &Path) -> PathBuf {
    fs::read_dir(path.join("data.mako/node/log/base"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|ext| ext == "log") && p.metadata().unwrap().len() > 0
        })
        .max()
        .expect("journal WAL")
}

async fn writer(path: &Path) {
    let f = open(path).await;
    let key = ReplicationTokenKey::from_bytes([13; 32]);
    let mut stream = live(&f, &key, None, None).await;
    let previous = stream.last_scanned_position();
    let mut lease = f.sequencer.lease(NonZeroU64::MIN).await.unwrap();
    assert_eq!(lease.start(), previous + 1);
    let wal = last_wal(path);
    let length = || wal.metadata().unwrap().len();
    // The reservation barrier. Capture the next cut between the mutation decision
    // (including its commit marker) and the publication of high water.
    let reserved = length();
    let mut request = input(
        &f,
        &mut lease,
        "power-first-1",
        json!({"id": "first", "value": 1, "team": "blue"}),
    );
    request.durability = Durability::Wal;
    let mut unissued = request.clone();
    unissued.commit_position = CommitPosition::new(previous + 2).unwrap();
    assert!(matches!(
        f.collection.create_document(unissued).await,
        Err(MutationError::PositionNotAllocated(p)) if p == previous + 2
    ));
    assert!(matches!(
        f.collection.create_document(request).await.unwrap(),
        MutationCommitOutcome::Applied(_)
    ));
    let first_commit = length();
    assert_eq!(
        f.sequencer.recover_high_water().await.unwrap(),
        previous + 1
    );
    assert_eq!(
        push(&f, "second", 2, None).await.status,
        PushOutcomeStatus::Accepted
    );
    let second_ack = length();
    let installed = if std::env::var(INSTALL).as_deref() == Ok("yes") {
        // An administrative operation interleaved with ordinary pushes.
        // Its barrier must also cover both documents and their changes.
        f.collection
            .install_collection_metadata(&metadata(), Durability::Sync)
            .await
            .unwrap();
        assert!(length() > second_ack);
        Some(length())
    } else {
        None
    };
    assert_eq!(
        push(&f, "third", 3, None).await.status,
        PushOutcomeStatus::Accepted
    );
    let last_ack = length();
    assert!(reserved < first_commit && first_commit < second_ack && second_ack < last_ack);
    let pull = pull(&f, None, 8).await;
    assert_eq!(pull.documents.len(), 3);
    stream.poll().await.unwrap();
    assert_eq!(stream.last_scanned_position(), previous + 3);
    let Some(LiveStreamEvent::Documents {
        documents,
        checkpoint,
        cursor,
    }) = stream.drain_events().next()
    else {
        panic!("expected live documents")
    };
    assert_eq!(documents, pull.documents);
    assert_eq!(last_wal(path), wal);
    assert_eq!(length(), last_ack);
    let saved = Saved {
        previous,
        reserved,
        first_commit,
        second_ack,
        installed,
        last_ack,
        pull,
        live: checkpoint,
        cursor,
    };
    println!("client-ready {}", serde_json::to_string(&saved).unwrap());
    std::io::stdout().flush().unwrap();
    std::io::stdin().read_line(&mut String::new()).unwrap();
    panic!("parent exited before killing the writer");
}

fn kill_writer(path: &Path, install: bool) -> Saved {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "power::saved_clients_resume_after_process_kill_and_power_cuts",
            "--nocapture",
        ])
        .env(WRITER, path)
        .env(INSTALL, if install { "yes" } else { "no" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .find_map(|line| {
            line.unwrap()
                .split_once("client-ready ")
                .map(|(_, body)| body.to_owned())
        });
    if output.is_some() {
        child.kill().unwrap();
    }
    assert_eq!(child.wait().unwrap().signal(), Some(9));
    serde_json::from_str(&output.unwrap()).unwrap()
}

fn copy_volume(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let destination = to.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_volume(&entry.path(), &destination);
        } else if kind.is_symlink() {
            symlink(fs::read_link(entry.path()).unwrap(), destination).unwrap();
        } else {
            assert!(kind.is_file());
            fs::copy(entry.path(), destination).unwrap();
        }
    }
}

async fn resume(path: &Path, saved: &Saved, survivors: usize) {
    let f = open(path).await;
    assert_eq!(
        f.collection.collection_metadata().await.unwrap(),
        saved.installed.map(|_| metadata())
    );
    let h = f.sequencer.committed_high_water().await.unwrap();
    assert!(h >= saved.previous + 3);
    assert_eq!(
        pull(&f, None, 8).await.documents,
        saved.pull.documents[..survivors]
    );
    for position in 1..=3 {
        let expected = if position <= survivors as u64 {
            SequenceDisposition::Committed
        } else {
            SequenceDisposition::Aborted
        };
        assert_eq!(
            f.sequencer
                .disposition(saved.previous + position)
                .await
                .unwrap(),
            Some(expected)
        );
    }
    // Both saved positions are usable immediately, even with no surviving
    // document. A cursor reconnect must retain its usual RESYNC behavior.
    let key = ReplicationTokenKey::from_bytes([13; 32]);
    let mut reconnect = live(&f, &key, None, Some(saved.cursor.clone())).await;
    assert_eq!(
        reconnect.drain_events().next(),
        Some(LiveStreamEvent::Resync {
            reason: ResyncReason::Reconnected
        })
    );
    let mut stream = live(&f, &key, Some(saved.live.clone()), None).await;
    assert_eq!(stream.last_scanned_position(), saved.previous + 3);
    let old = saved.pull.checkpoint.clone();
    assert!(pull(&f, Some(old.clone()), 1).await.documents.is_empty());
    for id in ["new-a", "new-b"] {
        assert_eq!(
            push(&f, id, 4, None).await.status,
            PushOutcomeStatus::Accepted
        );
    }
    assert_eq!(f.sequencer.committed_high_water().await.unwrap(), h + 2);
    let a = pull(&f, Some(old), 1).await;
    let b = pull(&f, Some(a.checkpoint), 1).await;
    assert_eq!(a.documents[0]["id"], "new-a");
    assert_eq!(b.documents[0]["id"], "new-b");
    assert!(pull(&f, Some(b.checkpoint), 1).await.documents.is_empty());
    stream.poll().await.unwrap();
    let Some(LiveStreamEvent::Documents { documents, .. }) = stream.drain_events().next() else {
        panic!("expected live changes")
    };
    assert_eq!(documents, [a.documents, b.documents].concat());

    // A push-only client assumes its own body, while a pull client also
    // knows the server revision. Both must get a usable master on conflict.
    if survivors < 3 {
        let mut assumed = saved.pull.documents[2].clone();
        for with_revision in [true, false] {
            if !with_revision {
                assumed.as_object_mut().unwrap().remove("_rev");
            }
            let result = push(&f, "third", 5, Some(assumed.clone())).await;
            assert_eq!(result.status, PushOutcomeStatus::Conflict);
            let master = result.master_state.unwrap();
            assert_eq!(
                master,
                json!({"id":"third", "team":"blue", "value":5, "_deleted":true})
            );
            if !with_revision {
                assert_eq!(
                    push(&f, "third", 6, Some(master)).await.status,
                    PushOutcomeStatus::Accepted
                );
            }
        }
    } else {
        // An acknowledged mutation and its receipt both survive process death.
        assert_eq!(
            push(&f, "third", 3, None).await.status,
            PushOutcomeStatus::Accepted
        );
        assert_eq!(pull(&f, None, 8).await.documents.len(), 5);
    }
    if survivors < 2 {
        // Losing the receipt can also free its client-supplied mutation ID.
        // A replacement made with that ID must not accept the lost revision.
        let mut lease = f.sequencer.lease(NonZeroU64::MIN).await.unwrap();
        create(
            &f,
            &mut lease,
            "power-mutation-second-2",
            json!({"id":"second","value":42,"team":"blue"}),
        )
        .await;
        let old = &saved.pull.documents[1];
        let stale = push(&f, "second", 43, Some(old.clone())).await;
        assert_eq!(stale.status, PushOutcomeStatus::Conflict);
        let current = stale.master_state.unwrap();
        assert_eq!(current["value"], 42);
        assert_ne!(current["_rev"], old["_rev"]);
    }
}

fn cut_log(copy: &Path, saved: &Saved, cut: u64) {
    let forced = saved.installed.unwrap_or(saved.reserved);
    assert!((forced..saved.last_ack).contains(&cut));
    let log = fs::OpenOptions::new()
        .write(true)
        .open(last_wal(copy))
        .unwrap();
    assert_eq!(log.metadata().unwrap().len(), saved.last_ack);
    log.set_len(cut).unwrap();
    log.sync_all().unwrap();
}

#[test]
fn upgrade_keeps_exact_leases_and_existing_receipts_revisions_and_checkpoints() {
    let root = tempfile::tempdir().unwrap();
    let config = RocksDbConfig::new(root.path().join("data"));
    block_on(async {
        let original = json!({"id":"first","team":"blue","value":1});
        let mutation_id = "power-legacy-create";
        let (receipt, saved) = {
            // The previous service issued exact leases and forced every write.
            let db = RocksDbAdapter::open(config.clone()).unwrap();
            let f = Fixture::with_engine(DocumentEngine::new(Arc::new(db)), Durability::Sync);
            let mut lease = f.sequencer.lease(NonZeroU64::MIN).await.unwrap();
            let mut request = input(&f, &mut lease, mutation_id, original.clone());
            request.durability = Durability::Sync;
            let MutationCommitOutcome::Applied(receipt) =
                f.collection.create_document(request).await.unwrap()
            else {
                panic!("legacy create must apply")
            };
            assert_eq!(f.sequencer.recover_high_water().await.unwrap(), 1);
            (receipt, pull(&f, None, 8).await)
        };
        let db = RocksDbAdapter::open_recovered(config).await.unwrap();
        let f = Fixture::with_engine(
            DocumentEngine::after_recovery(Arc::new(db)),
            Durability::Wal,
        );
        let mut lease = f.sequencer.lease(NonZeroU64::MIN).await.unwrap();
        assert_eq!(lease.start(), 2);
        let mut retry = input(&f, &mut lease, mutation_id, original);
        retry.durability = Durability::Wal;
        assert_eq!(
            f.collection.create_document(retry).await.unwrap(),
            MutationCommitOutcome::Replayed(receipt)
        );
        f.sequencer.mark_aborted(2).await.unwrap();
        assert_eq!(
            push(&f, "first", 2, Some(saved.documents[0].clone()))
                .await
                .status,
            PushOutcomeStatus::Accepted
        );
        let next = pull(&f, Some(saved.checkpoint), 8).await;
        assert_eq!(next.documents.len(), 1);
        assert_eq!(next.documents[0]["value"], 2);
    });
}

#[test]
fn saved_clients_resume_after_process_kill_and_power_cuts() {
    if let Some(path) = std::env::var_os(WRITER) {
        return block_on(writer(Path::new(&path)));
    }
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("volume");
    fs::create_dir(&source).unwrap();
    provision_production_volume(&source, identity()).unwrap();
    let saved = kill_writer(&source, false);
    assert_eq!(saved.previous, 0);
    for (cut, survivors) in [
        (saved.reserved, 0),
        (saved.reserved + 3, 0),
        (saved.first_commit, 1),
        (saved.second_ack, 2),
        (saved.last_ack - 1, 3),
    ] {
        let copy = root.path().join(format!("cut-{cut}"));
        copy_volume(&source, &copy);
        cut_log(&copy, &saved, cut);
        block_on(resume(&copy, &saved, survivors));
    }

    // Lose two successive tails. Neither the first owner's positions nor
    // the positions issued after recovering them may be reused.
    let twice = root.path().join("twice");
    copy_volume(&source, &twice);
    cut_log(&twice, &saved, saved.reserved);
    let second = kill_writer(&twice, false);
    assert!(second.previous >= 3);
    cut_log(&twice, &second, second.reserved);
    block_on(resume(&twice, &second, 0));
    block_on(resume(&source, &saved, 3));

    let admin = root.path().join("admin");
    fs::create_dir(&admin).unwrap();
    provision_production_volume(&admin, identity()).unwrap();
    let installed = kill_writer(&admin, true);
    cut_log(&admin, &installed, installed.installed.unwrap());
    block_on(resume(&admin, &installed, 2));
}
