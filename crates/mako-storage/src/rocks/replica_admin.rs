//! Local operator control of the database already linked into the application.
//! This socket never carries application reads, writes, or transactions.
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::SocketAddrV4,
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Status,
    AddLearner {
        replica_id: u16,
        raft_address: Option<SocketAddrV4>,
        transaction_address: Option<SocketAddrV4>,
        term: u64,
        membership_index: u64,
    },
    Promote {
        replica_id: u16,
        term: u64,
        membership_index: u64,
    },
    Remove {
        replica_id: u16,
        term: u64,
        membership_index: u64,
    },
}

pub(super) struct Listener {
    listener: UnixListener,
    path: PathBuf,
}
impl Listener {
    pub(super) fn bind(path: &Path) -> StorageResult<Self> {
        let invalid = || {
            StorageError::invalid(
                "replica_admin",
                "admin socket requires a private directory and an unused socket path",
            )
        };
        let parent = path.parent().ok_or_else(invalid)?;
        if !path.is_absolute()
            || std::fs::metadata(parent)
                .map_err(|_| invalid())?
                .permissions()
                .mode()
                & 0o077
                != 0
        {
            return Err(invalid());
        }
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if !meta.file_type().is_socket() {
                return Err(invalid());
            }
            match UnixStream::connect(path) {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    std::fs::remove_file(path).map_err(|_| invalid())?
                }
                _ => return Err(invalid()),
            }
        }
        let listener = UnixListener::bind(path).map_err(|_| invalid())?;
        let owned = Self {
            listener,
            path: path.to_owned(),
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| invalid())?;
        owned
            .listener
            .set_nonblocking(true)
            .map_err(|_| invalid())?;
        Ok(owned)
    }
    pub(super) fn poll(&self, adapter: &RocksDbAdapter) {
        // Bound both input size and work per lifecycle pass.
        for _ in 0..4 {
            let Ok((mut stream, _)) = self.listener.accept() else {
                break;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
            let mut input = Vec::new();
            let reply = match (&mut stream).take(4097).read_to_end(&mut input) {
                Ok(_) if input.len() <= 4096 => match serde_json::from_slice::<Request>(&input) {
                    Ok(request) => execute(adapter, request),
                    Err(_) => json!({"ok": false, "error": "invalid admin request"}),
                },
                _ => json!({"ok": false, "error": "admin request exceeds bounds"}),
            };
            let _ = stream.write_all(reply.to_string().as_bytes());
        }
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn status(adapter: &RocksDbAdapter) -> Value {
    let Ok(Some(s)) = adapter.replica_status() else {
        return json!({"ok": false, "error": "replica status unavailable"});
    };
    let peers: Vec<_> = s
        .peers
        .iter()
        .map(|peer| {
            json!({
                "id": peer.id, "raft_address": peer.raft_address,
                "transaction_address": peer.transaction_address,
            })
        })
        .collect();
    // The socket is local and private. Keep endpoint and failure details
    // here, out of public readiness and request errors.
    json!({
        "ok": true, "group_id": s.group_id, "replica_id": s.replica_id,
        "leader_id": s.leader_id, "term": s.term, "healthy": s.healthy,
        "stalled": s.stalled, "contact_age_ms": s.contact_age_ms, "peer_errors": s.peer_errors,
        "serving": adapter.accepts_requests(), "committed_index": s.committed_index,
        "applied_index": s.applied_index, "apply_lag": s.apply_lag(),
        "membership_index": s.membership_index, "membership_confirmed": s.membership_confirmed,
        "membership_confirmation_index": s.membership_confirmation_index,
        "peers": peers, "voters": s.voters, "learners": s.learners, "removed": s.removed,
        "learner_status": s.learner_status, "promotion": s.promotion,
        "awaiting_snapshot": s.awaiting_snapshot, "receiving_snapshot_index": s.receiving_snapshot_index,
        "installed_snapshot_index": s.installed_snapshot_index,
        "checkpoint_index": s.checkpoint_index, "checkpoint_bytes": s.checkpoint_bytes,
        "checkpointing": s.checkpointing, "checkpoint_error": s.checkpoint_error,
        "retained_log_bytes": s.retained_log_bytes, "applied_log_bytes": s.applied_log_bytes,
        "hard_log_limit_bytes": s.hard_log_limit_bytes,
    })
}
fn execute(adapter: &RocksDbAdapter, request: Request) -> Value {
    use mako_rocksdb::MembershipChange;
    let (term, index, change) = match request {
        Request::Status => return status(adapter),
        Request::AddLearner {
            replica_id,
            raft_address,
            transaction_address,
            term,
            membership_index,
        } => {
            let change = match (raft_address, transaction_address) {
                (Some(raft), Some(transaction)) => {
                    MembershipChange::AddPeer(mako_rocksdb::ReplicaPeer {
                        id: replica_id,
                        raft_address: raft.to_string(),
                        transaction_address: transaction.to_string(),
                    })
                }
                // A peer already declared in the bootstrap directory.
                (None, None) => MembershipChange::AddLearner(replica_id),
                _ => return json!({"ok": false, "error": "supply both replica addresses"}),
            };
            (term, membership_index, change)
        }
        Request::Promote {
            replica_id,
            term,
            membership_index,
        } => (
            term,
            membership_index,
            MembershipChange::Promote(replica_id),
        ),
        Request::Remove {
            replica_id,
            term,
            membership_index,
        } => (term, membership_index, MembershipChange::Remove(replica_id)),
    };
    if !adapter.accepts_requests() {
        return json!({"ok": false, "error": "replica is not serving"});
    }
    match adapter
        .db
        .change_membership(term, index, change, Duration::from_secs(2))
    {
        Ok(_) => status(adapter),
        Err(error) => membership_failure(status(adapter), error.kind()),
    }
}

// Incomplete on a membership change has a different meaning from a scan
// exceeding its bounds. Keep the leader's structured learner gaps in the reply.
fn membership_failure(mut reply: Value, kind: RocksErrorKind) -> Value {
    let (retryable, instruction) = match kind {
        RocksErrorKind::Busy | RocksErrorKind::TryAgain => (
            true,
            "this attempt did not commit. Check learner_status and retry with the current leader's term and membership index",
        ),
        RocksErrorKind::Incomplete | RocksErrorKind::UnknownCommit => (
            false,
            "membership outcome unknown. Inspect committed membership on the recovered leader before any further change",
        ),
        _ => (
            false,
            "inspect the request and current membership before continuing",
        ),
    };
    reply["ok"] = json!(false);
    reply["error"] = json!(format!("{kind:?}"));
    reply["retryable"] = json!(retryable);
    reply["instruction"] = json!(instruction);
    reply
}

/// One bounded operator request, not a remote database API.
pub fn replica_admin_request(socket: &Path, request: &Value) -> Result<Value, String> {
    let mut stream =
        UnixStream::connect(socket).map_err(|_| "cannot connect to local replica admin socket")?;
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .map_err(|_| "admin timeout setup failed")?;
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|_| "admin timeout setup failed")?;
    stream
        .write_all(request.to_string().as_bytes())
        .map_err(|_| "admin request failed")?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|_| "admin request failed")?;
    let mut reply = Vec::new();
    stream
        .take(65537)
        .read_to_end(&mut reply)
        .map_err(|_| "admin response failed")?;
    if reply.len() > 65536 {
        return Err("admin response exceeds limit".into());
    }
    serde_json::from_slice(&reply).map_err(|_| "invalid admin response".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn membership_errors_distinguish_refusal_from_an_unknown_outcome() {
        for kind in [RocksErrorKind::Busy, RocksErrorKind::TryAgain] {
            let reply = membership_failure(json!({"ok": true}), kind);
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["error"], format!("{kind:?}"));
            assert_eq!(reply["retryable"], true);
            assert!(
                reply["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("did not commit")
            );
        }
        for kind in [RocksErrorKind::Incomplete, RocksErrorKind::UnknownCommit] {
            // A status failure must not erase uncertainty about the edit.
            let reply =
                membership_failure(json!({"ok": false, "error": "status unavailable"}), kind);
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["error"], format!("{kind:?}"));
            assert_eq!(reply["retryable"], false);
            assert!(
                reply["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("outcome unknown")
            );
        }
        let invalid = membership_failure(json!({}), RocksErrorKind::InvalidArgument);
        assert_eq!(invalid["retryable"], false);
    }
}
