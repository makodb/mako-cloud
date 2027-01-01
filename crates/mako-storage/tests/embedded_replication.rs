//! Cloud application processes link the storage adapter and run their own Raft replicas.
use futures::executor::block_on;
use mako_config::{ReplicaPeerSettings, ReplicationSettings};
use mako_storage::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    num::NonZeroUsize,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(60);
fn identity() -> ProductionVolumeIdentity {
    ProductionVolumeIdentity::new("mako-data-plane", "embedded-fixture").unwrap()
}
fn keyspace() -> TenantKeyspace {
    TenantKeyspace::new("project", "live").unwrap()
}
fn config(path: &Path, replication: Option<ReplicationSettings>) -> ProductionRocksDbConfig {
    ProductionRocksDbConfig {
        cleanup: Some(mako_config::CleanupSettings::defaults_for(
            replication.is_some(),
        )),
        database_path: path.into(),
        identity: identity(),
        replication,
        maximum_batch_operations: NonZeroUsize::new(512).unwrap(),
        maximum_scan_items: NonZeroUsize::new(10000).unwrap(),
        transaction_lock_timeout: Duration::from_secs(2),
        transaction_expiration: Duration::from_secs(30),
        disk_warning_free_bytes: 2,
        disk_critical_free_bytes: 1,
    }
}
#[test]
fn linked_replica_child() {
    let Ok(path) = std::env::var("MAKO_EMBEDDED_PATH") else {
        return;
    };
    let path = PathBuf::from(path);
    let replication: Option<ReplicationSettings> =
        serde_json::from_str(&std::env::var("MAKO_EMBEDDED_REPLICATION").unwrap()).unwrap();
    if !path.exists() {
        std::fs::create_dir(&path).unwrap();
        provision_production_volume(&path, identity()).unwrap();
    }
    let replicated = replication.is_some();
    let storage = block_on(ProductionRocksDb::open(config(&path, replication))).unwrap();
    assert_eq!(storage.storage_health().synchronous_durability, replicated);
    assert_eq!(
        storage.readiness().required_durability,
        if replicated {
            Durability::Sync
        } else {
            Durability::Wal
        }
    );
    println!("REPLY {}", json!({"opened":true}));
    std::io::stdout().flush().unwrap();
    for line in std::io::stdin().lock().lines() {
        let r: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if r["command"] == "stop" {
            break;
        }
        let db = storage.adapter();
        let ks = keyspace();
        let reply = match r["command"].as_str().unwrap() {
            "status" => {
                let s = db.replica_status().unwrap().unwrap();
                json!({"group_id":s.group_id, "replica_id":s.replica_id, "leader_id":s.leader_id,
                    "checkpoint_bytes":s.checkpoint_bytes,
                    "contact_age_ms":s.contact_age_ms, "awaiting_snapshot":s.awaiting_snapshot,
                    "healthy":s.healthy, "stalled":s.stalled, "serving":db.accepts_requests(),
                    "health":format!("{:?}",block_on(db.health()).unwrap().status)})
            }
            "write" => {
                let mut batch = WriteBatch::new();
                let value = r["value"].as_str().unwrap().as_bytes();
                for key in ["left", "right"] {
                    batch.put(ks.document_key("rows", key).unwrap(), value);
                }
                // Only the standalone founder writes this row. Overwriting
                // left and right after promotion cannot repair a missing copy.
                if !db.is_replicated() {
                    batch.put(ks.document_key("rows", "founder").unwrap(), value);
                }
                batch.put(
                    ks.sequencer_key(SequencerKeyKind::Lease),
                    2u64.to_be_bytes(),
                );
                batch.put(
                    ks.sequencer_position_key(SequencerKeyKind::Committed, 1),
                    b"committed",
                );
                let result = block_on(db.write(batch, Durability::Sync));
                json!({"ok":result.is_ok(),"error":result.err().map(|e|e.to_string())})
            }
            "read" => {
                let left = block_on(db.get(&ks.document_key("rows", "left").unwrap()));
                let right = block_on(db.get(&ks.document_key("rows", "right").unwrap()));
                let high = block_on(db.get(&ks.sequencer_key(SequencerKeyKind::HighWater)));
                let founder = block_on(db.get(&ks.document_key("rows", "founder").unwrap()));
                match (left, right, high, founder) {
                    (Ok(left), Ok(right), Ok(high), Ok(founder)) => {
                        json!({"ok":true, "left":left, "right":right, "high":high, "founder":founder})
                    }
                    (Err(_), Err(_), Err(_), Err(_)) => json!({"ok":false}),
                    results => panic!("only some replica reads succeeded: {results:?}"),
                }
            }
            _ => panic!("unknown command"),
        };
        println!("REPLY {reply}");
        std::io::stdout().flush().unwrap();
    }
    block_on(storage.graceful_shutdown()).unwrap();
}
struct Application {
    log_path: PathBuf,
    socket: PathBuf,
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    reader: Option<thread::JoinHandle<()>>,
}
impl Application {
    fn start(root: &Path, id: usize, replication: Option<&ReplicationSettings>) -> Self {
        let socket = root.join(format!("admin-{id}.sock"));
        let replication = replication.cloned().map(|mut settings| {
            assert_eq!(usize::from(settings.replica_id), id);
            settings.admin_socket = Some(socket.clone());
            settings.validate().unwrap();
            settings
        });
        let log_path = root.join(format!("replica-{id}.stderr"));
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "linked_replica_child", "--nocapture"])
            .env("MAKO_EMBEDDED_PATH", root.join(format!("db-{id}")))
            .env(
                "MAKO_EMBEDDED_REPLICATION",
                serde_json::to_string(&replication).unwrap(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(log)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, output) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else {
                    break;
                };
                if let Some(reply) = line.strip_prefix("REPLY ")
                    && send.send(reply.to_owned()).is_err()
                {
                    break;
                }
            }
        });
        let mut app = Self {
            socket,
            log_path,
            child,
            input,
            output,
            reader: Some(reader),
        };
        let opened = app.receive();
        assert_eq!(opened["opened"], true, "logs: {}", root.display());
        app
    }
    fn stop(mut self) {
        writeln!(self.input, "{}", json!({"command":"stop"})).unwrap();
        self.input.flush().unwrap();
        assert!(self.child.wait().unwrap().success());
    }
    fn receive(&mut self) -> Value {
        let line = self.output.recv_timeout(TIMEOUT).unwrap_or_else(|e| {
            panic!(
                "application {}: {e}; exit {:?}; stderr {}",
                self.child.id(),
                self.child.try_wait(),
                std::fs::read_to_string(&self.log_path).unwrap_or_default()
            )
        });
        serde_json::from_str(&line).unwrap()
    }
    fn request(&mut self, request: Value) -> Value {
        writeln!(self.input, "{request}").unwrap();
        self.input.flush().unwrap();
        self.receive()
    }
    fn check_rows(&mut self, expected: &[u8]) -> Value {
        let read = self.request(json!({"command":"read"}));
        assert_eq!(read["ok"], true, "{read}");
        assert_eq!(read["left"], json!(expected), "{read}");
        assert_eq!(read["right"], read["left"], "{read}");
        assert_eq!(read["founder"], json!(b"original"), "{read}");
        read
    }
}
impl Drop for Application {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn leader(apps: &mut [Option<Application>]) -> usize {
    leader_before(apps, Instant::now() + TIMEOUT)
}

// A killed leader or a lost majority can leave an installed voter without
// contact for three election timeouts. Verify both sides of that boundary.
fn contact_expired(i: usize, status: &Value) -> bool {
    assert_eq!(status["replica_id"], i + 1, "{status}");
    assert_eq!(status["awaiting_snapshot"], false, "{status}");
    let reason = status["stalled"].as_str().unwrap_or_default();
    let expired = match &status["contact_age_ms"] {
        Value::Null => reason.contains("(none since startup)"),
        age => age.as_u64().unwrap() >= 9_000,
    };
    if expired {
        assert_eq!(status["healthy"], false, "{status}");
        assert_eq!(status["serving"], false, "{status}");
        let expected = if status["leader_id"] == status["replica_id"] {
            "no contact with a voting majority for three election timeouts"
        } else {
            "no contact with a leader for three election timeouts"
        };
        assert!(reason.starts_with(expected), "{status}");
    } else {
        assert_eq!(status["healthy"], true, "{status}");
    }
    expired
}

// After a deliberate outage, require every survivor to regain contact
// before checking leadership. Both phases share the original deadline.
fn leader_after_loss(apps: &mut [Option<Application>]) -> usize {
    let end = Instant::now() + TIMEOUT;
    loop {
        let mut recovered = true;
        let mut serving = false;
        for (i, app) in apps.iter_mut().enumerate() {
            if let Some(app) = app {
                let status = app.request(json!({"command":"status"}));
                recovered &= !contact_expired(i, &status) && status["leader_id"].is_number();
                serving |= status["serving"] == true;
            }
        }
        assert!(Instant::now() < end, "leader contact deadline");
        if recovered && serving {
            return leader_before(apps, end);
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn leader_before(apps: &mut [Option<Application>], end: Instant) -> usize {
    loop {
        let mut serving = None;
        for (i, app) in apps.iter_mut().enumerate() {
            if let Some(app) = app {
                let status = app.request(json!({"command":"status"}));
                assert_eq!(status["healthy"], true, "{status}");
                if status["serving"] == true {
                    assert_eq!(status["leader_id"], i + 1, "{status}");
                    assert!(serving.replace(i).is_none(), "multiple serving leaders");
                }
            }
        }
        assert!(Instant::now() < end, "leader election deadline");
        if let Some(i) = serving {
            return i;
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn ops(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_mako-storage-ops"))
        .arg(args[0])
        .args(
            args[1..]
                .chunks_exact(2)
                .map(|p| format!("{}={}", p[0], p[1])),
        )
        .output()
        .unwrap();
    let reply: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("ops failed: {output:?}"));
    assert_eq!(output.status.success(), reply["ok"], "{reply}");
    reply
}
fn admin(app: &Application) -> Value {
    let status = ops(&[
        "replica",
        "--socket",
        app.socket.to_str().unwrap(),
        "--action",
        "status",
    ]);
    assert_eq!(status["ok"], true, "{status}");
    assert!(status.get("stalled").is_some());
    status
}

fn change(
    app: &Application,
    status: &Value,
    action: &str,
    id: u16,
    peer: Option<&ReplicaPeerSettings>,
) -> Value {
    let id = id.to_string();
    let term = status["term"].to_string();
    let index = status["membership_index"].to_string();
    let mut args = vec![
        "replica",
        "--socket",
        app.socket.to_str().unwrap(),
        "--action",
        action,
        "--replica-id",
        &id,
        "--term",
        &term,
        "--membership-index",
        &index,
        "--confirm",
        "CHANGE_MEMBERSHIP",
    ];
    let (raft, transaction);
    if let Some(peer) = peer {
        raft = peer.raft_address.to_string();
        transaction = peer.transaction_address.to_string();
        args.extend([
            "--raft-address",
            &raft,
            "--transaction-address",
            &transaction,
        ]);
    }
    ops(&args)
}

fn member(app: &Application, action: &str, id: u16, peer: Option<&ReplicaPeerSettings>) -> Value {
    let until = Instant::now() + TIMEOUT;
    let mut uncertain = false;
    loop {
        let status = admin(app);
        let field = match action {
            "add_learner" => "learners",
            "promote" => "voters",
            "remove" => "removed",
            _ => unreachable!(),
        };
        if status[field].as_array().unwrap().contains(&json!(id)) {
            return status;
        }
        if !uncertain {
            let reply = change(app, &status, action, id, peer);
            if reply["ok"] != true {
                match reply["error"].as_str() {
                    Some("Busy" | "TryAgain") => assert_eq!(reply["retryable"], true, "{reply}"),
                    Some("Incomplete") => {
                        assert_eq!(reply["retryable"], false, "{reply}");
                        // Observe the original change without resubmitting it.
                        uncertain = true;
                    }
                    _ => panic!("unexpected membership reply: {reply}"),
                }
            }
        }
        assert!(Instant::now() < until, "membership deadline: {status}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn add(app: &Application, peer: &ReplicaPeerSettings) -> ReplicationSettings {
    let id = peer.id;
    let status = member(app, "add_learner", id, Some(peer));
    assert_eq!(status["learners"], json!([id]));
    let learner = &status["learner_status"][0];
    assert_eq!(learner["id"], id);
    assert_eq!(learner["ready"], false);
    assert_eq!(learner["offline"], true);
    assert!(learner["bytes_behind"].is_number());
    assert!(learner["entries_behind"].is_number());
    // No predeclared peers or files from another application. Build the
    // learner's bootstrap exclusively from the committed leader response.
    let settings = ReplicationSettings {
        admin_socket: None,
        group_id: status["group_id"].as_u64().unwrap(),
        replica_id: id,
        initial_voters: serde_json::from_value(status["voters"].clone()).unwrap(),
        peers: serde_json::from_value(status["peers"].clone()).unwrap(),
    };
    assert!(settings.peers.contains(peer));
    settings
}

fn check_missing_image(path: &Path, replication: Option<&ReplicationSettings>) {
    // Leave the real journal and generation intact. The operator-facing
    // image link alone has been lost, or replaced with an empty directory.
    let data = path.join("data");
    let saved = path.join("saved-data");
    let marker = path.join(MARKER_FILE_NAME);
    let original = std::fs::read(&marker).unwrap();
    let mut provisioned = read_volume_marker(path).unwrap();
    provisioned.state = VolumeState::Provisioned;
    let bytes = serde_json::to_vec(&provisioned).unwrap();
    std::fs::write(&marker, &bytes).unwrap();
    std::fs::rename(&data, &saved).unwrap();
    for empty in [false, true] {
        if empty {
            std::fs::create_dir(&data).unwrap();
        }
        assert!(path.join("data.mako/node/log/FORMAT").is_file());
        let error =
            block_on(ProductionRocksDb::open(config(path, replication.cloned()))).unwrap_err();
        assert_eq!(error.operation, "production_open");
        assert_eq!(error.kind, StorageErrorKind::Unavailable);
        assert_eq!(std::fs::read(&marker).unwrap(), bytes);
        assert_eq!(data.exists(), empty);
        if empty {
            std::fs::remove_dir(&data).unwrap();
        }
    }
    std::fs::rename(saved, &data).unwrap();
    std::fs::write(marker, original).unwrap();
}

#[test]
fn cloud_replicas_grow_in_place_recover_application_state_and_replace_a_voter() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let start = 10000 + (std::process::id() % 15000) as u16;
    let sockets: Vec<_> = (start..32000)
        .filter_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
        .take(8)
        .collect();
    let ports: Vec<_> = sockets.iter().map(|s| s.local_addr().unwrap()).collect();
    assert_eq!(ports.len(), 8);
    let peers: Vec<_> = ports
        .chunks_exact(2)
        .enumerate()
        .map(|(i, pair)| ReplicaPeerSettings {
            id: i as u16 + 1,
            raft_address: pair[0],
            transaction_address: pair[1],
        })
        .collect();
    drop(sockets);

    let mut local = Application::start(root, 1, None);
    assert_eq!(
        local.request(json!({"command":"write","value":"original"}))["ok"],
        true
    );
    let local_status = local.request(json!({"command":"status"}));
    assert_eq!(local_status["checkpoint_bytes"], 2_u64 << 30);
    let group = local_status["group_id"].as_u64().unwrap();
    assert_ne!(group, 0);
    local.stop();
    check_missing_image(&root.join("db-1"), None);

    let mut settings = vec![ReplicationSettings {
        admin_socket: None,
        group_id: 87002,
        replica_id: 1,
        initial_voters: vec![1],
        peers: vec![peers[0].clone()],
    }];
    let mut apps: Vec<Option<Application>> = vec![None, None, None, None];
    apps[0] = Some(Application::start(root, 1, Some(&settings[0])));
    assert_eq!(leader(&mut apps), 0);
    assert_eq!(admin(apps[0].as_ref().unwrap())["group_id"], group);

    for i in 1..=2 {
        let current = leader(&mut apps);
        let founder = apps[current].as_ref().unwrap();
        let learner = add(founder, &peers[i]);
        assert_eq!(learner.group_id, group);
        if i == 1 {
            let denied = change(founder, &admin(founder), "promote", 2, None);
            assert_eq!(denied["ok"], false, "{denied}");
            assert_eq!(denied["error"], "Busy", "{denied}");
            assert_eq!(denied["retryable"], true);
            assert_eq!(denied["learner_status"][0]["id"], 2);
            assert_eq!(denied["learner_status"][0]["offline"], true);
            assert!(denied["learner_status"][0]["entries_behind"].is_number());
            assert!(denied["learner_status"][0]["bytes_behind"].is_number());
            assert_eq!(admin(founder)["voters"], json!([1]));
            // This remains a live group even with just one voting member.
            // A restart without the settings must not bypass term recovery.
            apps[current].take().unwrap().stop();
            let error =
                block_on(ProductionRocksDb::open(config(&root.join("db-1"), None))).unwrap_err();
            assert_eq!(error.operation, "replication_config", "{error:?}");
            assert!(error.message.contains("MAKO_RAFT_CONFIG_FILE"));
            apps[current] = Some(Application::start(root, 1, Some(&settings[0])));
            assert_eq!(leader(&mut apps), current);
            assert_eq!(
                admin(apps[current].as_ref().unwrap())["learners"],
                json!([2])
            );
        }
        settings.push(learner);
        assert!(!root.join(format!("db-{}", i + 1)).exists());
        apps[i] = Some(Application::start(root, i + 1, Some(&settings[i])));
        let follower = apps[i].as_mut().unwrap();
        assert_eq!(
            follower.request(json!({"command":"status"}))["serving"],
            false
        );
        assert_eq!(
            follower.request(json!({"command":"write","value":"forbidden"}))["ok"],
            false
        );
        assert_eq!(follower.request(json!({"command":"read"}))["ok"], false);
        assert_eq!(admin(follower)["serving"], false);
        if i == 1 {
            apps[i].take().unwrap().stop();
            apps[i] = Some(Application::start(root, i + 1, Some(&settings[i])));
        }
        let promoted = member(
            apps[current].as_ref().unwrap(),
            "promote",
            peers[i].id,
            None,
        );
        assert_eq!(promoted["checkpoint_bytes"], 256_u64 << 20);
        // installed_snapshot_index only records installs in this process. The
        // first image can arrive on either side of the restart. Check its durable
        // checkpoint and application of the log through the leader's promotion.
        let committed = promoted["committed_index"].as_u64().unwrap();
        let until = Instant::now() + TIMEOUT;
        loop {
            let status = admin(apps[i].as_ref().unwrap());
            assert_eq!(status["group_id"], group);
            assert_eq!(status["replica_id"], i + 1);
            if status["healthy"] == true
                && status["awaiting_snapshot"] == false
                && status["checkpoint_index"].as_u64().unwrap() > 0
                && status["applied_index"].as_u64().unwrap() >= committed
                && status["membership_index"] == promoted["membership_index"]
                && status["voters"] == promoted["voters"]
            {
                assert_eq!(status["checkpoint_bytes"], 256_u64 << 20);
                break;
            }
            assert!(
                Instant::now() < until,
                "new voter did not apply through leader commit {committed}: {status}"
            );
        }
    }
    let first = leader(&mut apps);
    let read = apps[first].as_mut().unwrap().check_rows(b"original");
    assert_eq!(
        read["high"],
        json!(1u64.to_be_bytes().to_vec()),
        "per-term sequencer recovery: {read}"
    );
    assert_eq!(
        apps[first]
            .as_mut()
            .unwrap()
            .request(json!({"command":"write","value":"acknowledged"}))["ok"],
        true
    );
    drop(apps[first].take());
    check_missing_image(
        &root.join(format!("db-{}", first + 1)),
        Some(&settings[first]),
    );
    let next = leader_after_loss(&mut apps);
    apps[next].as_mut().unwrap().check_rows(b"acknowledged");
    let other = (0..3).find(|&i| i != first && i != next).unwrap();
    drop(apps[other].take());
    let until = Instant::now() + TIMEOUT;
    while apps[next]
        .as_mut()
        .unwrap()
        .request(json!({"command":"status"}))["serving"]
        == true
    {
        assert!(Instant::now() < until, "lost quorum remained ready");
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        apps[next]
            .as_mut()
            .unwrap()
            .request(json!({"command":"write","value":"isolated"}))["ok"],
        false
    );
    loop {
        let status = admin(apps[next].as_ref().unwrap());
        assert_eq!(status["serving"], false, "{status}");
        if contact_expired(next, &status) {
            assert_eq!(status["leader_id"], next + 1, "{status}");
            assert!(status["contact_age_ms"].is_number(), "{status}");
            assert!(
                status["stalled"]
                    .as_str()
                    .is_some_and(|reason| !reason.trim().is_empty()),
                "{status}"
            );
            break;
        }
        assert!(
            Instant::now() < until,
            "no reason for lost quorum: {status}"
        );
        thread::sleep(Duration::from_millis(100));
    }
    for i in [first, other] {
        apps[i] = Some(Application::start(root, i + 1, Some(&settings[i])));
    }
    let current = leader_after_loss(&mut apps);
    let replacement = add(apps[current].as_ref().unwrap(), &peers[3]);
    assert_eq!(replacement.group_id, group);
    apps[3] = Some(Application::start(root, 4, Some(&replacement)));
    member(apps[current].as_ref().unwrap(), "promote", 4, None);
    let removed = (0..3).find(|&i| i != current).unwrap();
    member(
        apps[current].as_ref().unwrap(),
        "remove",
        removed as u16 + 1,
        None,
    );
    let status = admin(apps[current].as_ref().unwrap());
    let stale = replica_admin_request(
        &apps[current].as_ref().unwrap().socket,
        &json!({"action":"remove","replica_id":4,"term":status["term"],"membership_index":0}),
    )
    .unwrap();
    assert_eq!(stale["ok"], false, "stale membership CAS was accepted");
    assert_eq!(
        apps[current]
            .as_mut()
            .unwrap()
            .request(json!({"command":"write","value":"replacement"}))["ok"],
        true
    );
    drop(apps[current].take());
    drop(apps[removed].take());
    let final_leader = leader_after_loss(&mut apps);
    apps[final_leader]
        .as_mut()
        .unwrap()
        .check_rows(b"replacement");

    // Remove the absent voter, then the leader itself. Both voters must
    // stay up until the survivor has learned the committed removal.
    let departing = apps[final_leader].as_ref().unwrap();
    let mut pair = member(departing, "remove", peers[current].id, None);
    assert_eq!(pair["voters"].as_array().unwrap().len(), 2);
    let survivor = (0..apps.len())
        .find(|&i| i != final_leader && apps[i].is_some())
        .unwrap();
    let until = Instant::now() + TIMEOUT;
    // A subsequent proposal is refused while the earlier configuration
    // is still propagating. Wait for both voters to confirm it.
    while pair["membership_confirmed"] != 2 {
        assert!(Instant::now() < until, "unconfirmed pair: {pair}");
        thread::sleep(Duration::from_millis(40));
        pair = admin(departing);
    }
    let reply = change(departing, &pair, "remove", peers[final_leader].id, None);
    if reply["ok"] != true {
        assert_eq!(reply["error"], "Incomplete", "{reply}");
        assert_eq!(reply["retryable"], false, "{reply}");
    }
    let remaining = apps[survivor].as_mut().unwrap();
    loop {
        let status = admin(remaining);
        if status["serving"] == true && status["voters"] == json!([peers[survivor].id]) {
            assert_eq!(status["group_id"], group);
            assert!(
                status["removed"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(peers[final_leader].id))
            );
            break;
        }
        assert!(
            Instant::now() < until,
            "single voter did not recover: {status}"
        );
        thread::sleep(Duration::from_millis(40));
    }
    remaining.check_rows(b"replacement");
    assert_eq!(
        remaining.request(json!({"command":"write","value":"alone"}))["ok"],
        true
    );
    remaining.check_rows(b"alone");
    drop(apps);
}
