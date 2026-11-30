//! Local operator control of the database already linked into the application.
//! This socket never carries application reads, writes, or transactions.
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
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
    match adapter.replica_status() {
        Ok(Some(s)) => json!({"ok": true, "group_id": s.group_id, "replica_id": s.replica_id,
            "leader_id": s.leader_id, "term": s.term, "healthy": s.healthy,
            "serving": adapter.accepts_requests(), "committed_index": s.committed_index,
            "applied_index": s.applied_index, "apply_lag": s.apply_lag(),
            "membership_index": s.membership_index, "voters": s.voters,
            "learners": s.learners, "removed": s.removed}),
        _ => json!({"ok": false, "error": "replica status unavailable"}),
    }
}
fn execute(adapter: &RocksDbAdapter, request: Request) -> Value {
    use mako_rocksdb::MembershipChange;
    let (term, index, change) = match request {
        Request::Status => return status(adapter),
        Request::AddLearner {
            replica_id,
            term,
            membership_index,
        } => (
            term,
            membership_index,
            MembershipChange::AddLearner(replica_id),
        ),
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
        Err(e) => json!({"ok": false, "error": format!("{:?}", e.kind()),
            "instruction": "inspect current membership before retrying; an incomplete result may have committed"}),
    }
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
