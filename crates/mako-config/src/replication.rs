//! Per-database embedded Raft settings. No engine dependency or process launcher.
use crate::{ConfigDiagnostic, invalid};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io::Read, net::SocketAddr, path::Path};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplicaPeerSettings {
    pub id: u16,
    pub raft_address: SocketAddr,
    pub transaction_address: SocketAddr,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplicationSettings {
    /// Optional local operator socket. Its parent must be private, mode 0700.
    #[serde(default)]
    pub admin_socket: Option<std::path::PathBuf>,
    pub group_id: u64,
    pub replica_id: u16,
    pub initial_voters: Vec<u16>,
    pub peers: Vec<ReplicaPeerSettings>,
}
impl ReplicationSettings {
    pub fn read(path: &Path) -> Result<Self, ConfigDiagnostic> {
        let error = || {
            invalid(
                "storage.replication",
                "cannot read a valid bounded replica configuration",
            )
        };
        if !path.is_absolute() {
            return Err(error());
        }
        let file = std::fs::File::open(path).map_err(|_| error())?;
        let mut bytes = Vec::new();
        file.take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| error())?;
        if bytes.len() > 65536 {
            return Err(error());
        }
        let settings: Self = serde_json::from_slice(&bytes).map_err(|_| error())?;
        settings.validate()?;
        Ok(settings)
    }
    pub fn validate(&self) -> Result<(), ConfigDiagnostic> {
        let error = || {
            invalid(
                "storage.replication",
                "require a group, unique replica IDs and fixed peer endpoints, and valid initial voters",
            )
        };
        if self.admin_socket.as_ref().is_some_and(|p| !p.is_absolute())
            || self.group_id == 0
            || self.peers.is_empty()
            || self.peers.len() > 1024
            || self.initial_voters.is_empty()
        {
            return Err(error());
        }
        let mut ids = BTreeSet::new();
        let mut endpoints = BTreeSet::new();
        for peer in &self.peers {
            if peer.id == u16::MAX || !ids.insert(peer.id) {
                return Err(error());
            }
            for address in [peer.raft_address, peer.transaction_address] {
                if address.port() == 0
                    || address.ip().is_unspecified()
                    || address.ip().is_multicast()
                    || !endpoints.insert(address)
                {
                    return Err(error());
                }
            }
        }
        if !ids.contains(&self.replica_id)
            || self.initial_voters.iter().any(|id| !ids.contains(id))
            || self.initial_voters.iter().collect::<BTreeSet<_>>().len()
                != self.initial_voters.len()
        {
            return Err(error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn settings() -> ReplicationSettings {
        ReplicationSettings {
            admin_socket: None,
            group_id: 91,
            replica_id: 2,
            initial_voters: vec![1],
            peers: (1..=2)
                .map(|id| ReplicaPeerSettings {
                    id,
                    raft_address: format!("127.0.0.1:{}", 9000 + id).parse().unwrap(),
                    transaction_address: format!("127.0.0.1:{}", 9100 + id).parse().unwrap(),
                })
                .collect(),
        }
    }
    #[test]
    fn replica_configuration_checks_identity_membership_and_endpoint_collisions() {
        let s = settings();
        s.validate().unwrap();
        assert_eq!(
            serde_json::from_slice::<ReplicationSettings>(&serde_json::to_vec(&s).unwrap())
                .unwrap(),
            s
        );
        let mut s = settings();
        s.group_id = 0;
        assert!(s.validate().is_err());
        let mut s = settings();
        s.initial_voters.push(3);
        assert!(s.validate().is_err());
        let mut s = settings();
        s.peers[1].raft_address = s.peers[0].transaction_address;
        assert!(s.validate().is_err());
        let mut s = settings();
        s.replica_id = 3;
        assert!(s.validate().is_err());
        let mut s = settings();
        s.initial_voters.push(1);
        assert!(s.validate().is_err());
        let mut value = serde_json::to_value(settings()).unwrap();
        value["remote_database_url"] = serde_json::json!("bad");
        assert!(serde_json::from_value::<ReplicationSettings>(value).is_err());
    }
}
