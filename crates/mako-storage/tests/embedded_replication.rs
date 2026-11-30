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
    let id: u16 = std::env::var("MAKO_EMBEDDED_ID").unwrap().parse().unwrap();
    let ports: Vec<u16> =
        serde_json::from_str(&std::env::var("MAKO_EMBEDDED_PORTS").unwrap()).unwrap();
    let admin = tempfile::Builder::new()
        .prefix("cra-")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::set_permissions(admin.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = admin.path().join("admin.sock");
    let replication = (id != 0).then(|| ReplicationSettings {
        admin_socket: Some(socket.clone()),
        group_id: 87002,
        replica_id: id,
        initial_voters: vec![1, 2, 3],
        peers: (0..4)
            .map(|i| ReplicaPeerSettings {
                id: i as u16 + 1,
                raft_address: format!("127.0.0.1:{}", ports[i * 2]).parse().unwrap(),
                transaction_address: format!("127.0.0.1:{}", ports[i * 2 + 1]).parse().unwrap(),
            })
            .collect(),
    });
    if !path.exists() {
        std::fs::create_dir(&path).unwrap();
        provision_production_volume(&path, identity()).unwrap();
    }
    let storage = block_on(ProductionRocksDb::open(config(&path, replication))).unwrap();
    println!("REPLY {}", json!({"opened":true, "socket":socket}));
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
                let s = db.replica_status().unwrap();
                json!({"healthy":s.as_ref().is_none_or(|s|s.healthy), "serving":db.accepts_requests(),
                    "health":format!("{:?}",block_on(db.health()).unwrap().status)})
            }
            "write" => {
                let mut batch = WriteBatch::new();
                for key in ["left", "right"] {
                    batch.put(
                        ks.document_key("rows", key).unwrap(),
                        r["value"].as_str().unwrap().as_bytes(),
                    );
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
                json!({"ok":left.is_ok() && right.is_ok() && high.is_ok(), "left":left.ok().flatten(),
                    "right":right.ok().flatten(),"high":high.ok().flatten()})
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
    fn start(root: &Path, id: usize, ports: &[u16]) -> Self {
        let log_path = root.join(format!("replica-{id}.stderr"));
        let log = std::fs::File::create(&log_path).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "linked_replica_child", "--nocapture"])
            .env("MAKO_EMBEDDED_PATH", root.join(format!("db-{id}")))
            .env("MAKO_EMBEDDED_ID", id.to_string())
            .env("MAKO_EMBEDDED_PORTS", serde_json::to_string(ports).unwrap())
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
            socket: PathBuf::new(),
            log_path,
            child,
            input,
            output,
            reader: Some(reader),
        };
        let opened = app.receive();
        assert_eq!(opened["opened"], true, "logs: {}", root.display());
        app.socket = opened["socket"].as_str().unwrap().into();
        app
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
    let end = Instant::now() + TIMEOUT;
    loop {
        for (i, app) in apps.iter_mut().enumerate() {
            if let Some(app) = app {
                let status = app.request(json!({"command":"status"}));
                assert_eq!(status["healthy"], true, "{status}");
                if status["serving"] == true {
                    return i;
                }
            }
        }
        assert!(Instant::now() < end, "leader election deadline");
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
    assert!(
        output.status.success(),
        "ops failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn admin(app: &Application) -> Value {
    ops(&[
        "replica",
        "--socket",
        app.socket.to_str().unwrap(),
        "--action",
        "status",
    ])
}
fn member(app: &Application, action: &str, id: u16) {
    let until = Instant::now() + TIMEOUT;
    loop {
        let status = admin(app);
        let field = match action {
            "add_learner" => "learners",
            "promote" => "voters",
            _ => "removed",
        };
        if status[field].as_array().unwrap().contains(&json!(id)) {
            return;
        }
        let reply = replica_admin_request(&app.socket, &json!({"action":action,"replica_id":id,"term":status["term"],"membership_index":status["membership_index"]})).unwrap();
        assert!(Instant::now() < until, "membership deadline: {reply}");
        thread::sleep(Duration::from_millis(100));
    }
}
#[test]
fn seeded_cloud_replicas_recover_application_state_and_replace_a_voter() {
    let root = std::env::temp_dir().join(format!("cloud-embedded-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let sockets: Vec<_> = (41000..64000)
        .filter_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
        .take(8)
        .collect();
    let ports: Vec<_> = sockets
        .iter()
        .map(|s| s.local_addr().unwrap().port())
        .collect();
    assert_eq!(ports.len(), 8);
    drop(sockets);
    let mut local = Application::start(&root, 0, &ports);
    assert_eq!(
        local.request(json!({"command":"write","value":"seed"}))["ok"],
        true
    );
    writeln!(local.input, "{}", json!({"command":"stop"})).unwrap();
    local.input.flush().unwrap();
    assert!(local.child.wait().unwrap().success());
    drop(local);
    let source = root.join("db-0");
    fence_production_volume(&source, &identity()).unwrap();
    let mut receipts = Vec::new();
    for id in 1..=4 {
        let destination = root.join(format!("db-{id}"));
        receipts.push(ops(&[
            "seed-replica",
            "--database-path",
            source.to_str().unwrap(),
            "--destination-path",
            destination.to_str().unwrap(),
            "--service",
            "mako-data-plane",
            "--database-id",
            "embedded-fixture",
            "--confirm",
            "SEED_REPLICA",
        ]));
    }
    assert!(receipts.windows(2).all(|w| w[0] == w[1]));
    let mut apps: Vec<Option<Application>> = vec![None, None, None, None];
    apps[0] = Some(Application::start(&root, 1, &ports));
    let follower = apps[0].as_mut().unwrap();
    assert_eq!(
        follower.request(json!({"command":"status"}))["serving"],
        false
    );
    assert_eq!(
        follower.request(json!({"command":"write","value":"forbidden"}))["ok"],
        false
    );
    assert_eq!(admin(follower)["serving"], false);
    writeln!(follower.input, "{}", json!({"command":"stop"})).unwrap();
    follower.input.flush().unwrap();
    assert!(follower.child.wait().unwrap().success());
    drop(apps[0].take());
    apps[0] = Some(Application::start(&root, 1, &ports));
    for (i, slot) in apps.iter_mut().enumerate().take(3).skip(1) {
        *slot = Some(Application::start(&root, i + 1, &ports));
    }
    let first = leader(&mut apps);
    let read = apps[first]
        .as_mut()
        .unwrap()
        .request(json!({"command":"read"}));
    assert_eq!(read["left"], json!(b"seed".to_vec()), "{read}");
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
    let next = leader(&mut apps);
    let read = apps[next]
        .as_mut()
        .unwrap()
        .request(json!({"command":"read"}));
    assert_eq!(read["left"], json!(b"acknowledged".to_vec()));
    assert_eq!(read["right"], read["left"]);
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
    for i in [first, other] {
        apps[i] = Some(Application::start(&root, i + 1, &ports));
    }
    let current = leader(&mut apps);
    apps[3] = Some(Application::start(&root, 4, &ports));
    member(apps[current].as_ref().unwrap(), "add_learner", 4);
    member(apps[current].as_ref().unwrap(), "promote", 4);
    let removed = (0..3).find(|&i| i != current).unwrap();
    member(
        apps[current].as_ref().unwrap(),
        "remove",
        removed as u16 + 1,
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
    let final_leader = leader(&mut apps);
    let read = apps[final_leader]
        .as_mut()
        .unwrap()
        .request(json!({"command":"read"}));
    assert_eq!(read["left"], json!(b"replacement".to_vec()));
    assert_eq!(read["right"], read["left"]);
    drop(apps);
    std::fs::remove_dir_all(root).unwrap();
}
