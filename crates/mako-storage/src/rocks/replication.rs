//! Application recovery belongs to each leadership term, not process startup.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64};

#[derive(Default)]
pub(super) struct State {
    prepared_term: AtomicU64,
    stopping: Arc<AtomicBool>,
}
pub(super) struct Owner {
    stop: Arc<AtomicBool>,
    workers: Mutex<Vec<thread::JoinHandle<()>>>,
}
struct RecoveryLifetime(Arc<State>);
impl Drop for RecoveryLifetime {
    fn drop(&mut self) {
        self.0.prepared_term.store(0, Ordering::Release);
        self.0.stopping.store(true, Ordering::Release);
    }
}
impl Owner {
    pub(super) fn start(adapter: &RocksDbAdapter) -> StorageResult<Arc<Self>> {
        let admin = adapter
            .config
            .replication
            .as_ref()
            .and_then(|c| c.admin_socket.as_deref())
            .map(super::replica_admin::Listener::bind)
            .transpose()?;
        let stop = adapter
            .replica_state
            .as_ref()
            .expect("replicated adapter")
            .stopping
            .clone();
        let stopping = stop.clone();
        let mut worker_adapter = adapter.clone();
        // The worker owns data/state, never its join owner. Dropping the last
        // application adapter stops this worker and releases the database lock.
        worker_adapter.replica_owner = None;
        let worker = thread::Builder::new()
            .name("cloud-replica-lifecycle".into())
            .spawn(move || {
                let state = worker_adapter
                    .replica_state
                    .as_ref()
                    .expect("replicated adapter")
                    .clone();
                let _lifetime = RecoveryLifetime(state.clone());
                while !stopping.load(Ordering::Acquire) {
                    let observed = worker_adapter
                        .db
                        .check_authority(Duration::from_millis(500));
                    match observed {
                        Ok(status)
                            if status.term != state.prepared_term.load(Ordering::Acquire)
                                || !worker_adapter.db.pending_transactions().is_empty() =>
                        {
                            state.prepared_term.store(0, Ordering::Release);
                            worker_adapter.initializing_term = Some(status.term);
                            let prepared = worker_adapter.prepare_replica_term(status.term);
                            worker_adapter.initializing_term = None;
                            if prepared.is_ok() && !stopping.load(Ordering::Acquire) {
                                state.prepared_term.store(status.term, Ordering::Release);
                            }
                        }
                        Ok(_) => (),
                        Err(_) => {
                            state.prepared_term.store(0, Ordering::Release);
                        }
                    }
                    thread::park_timeout(Duration::from_millis(200));
                }
                state.prepared_term.store(0, Ordering::Release);
            })
            .map_err(|_| {
                StorageError::new(
                    StorageErrorKind::Unavailable,
                    "replica_start",
                    false,
                    "cannot start replica lifecycle worker",
                )
            })?;
        let owner = Arc::new(Self {
            stop,
            workers: Mutex::new(vec![worker]),
        });
        if let Some(admin) = admin {
            let stopping = owner.stop.clone();
            let mut admin_adapter = adapter.clone();
            admin_adapter.replica_owner = None;
            // Status stays available while application recovery scans tenants.
            let worker = thread::Builder::new()
                .name("cloud-replica-admin".into())
                .spawn(move || {
                    while !stopping.load(Ordering::Acquire) {
                        admin.poll(&admin_adapter);
                        thread::park_timeout(Duration::from_millis(100));
                    }
                })
                .map_err(|_| {
                    StorageError::new(
                        StorageErrorKind::Unavailable,
                        "replica_admin",
                        false,
                        "cannot start replica admin worker",
                    )
                })?;
            owner
                .workers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(worker);
        }
        Ok(owner)
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let workers = std::mem::take(self.workers.get_mut().unwrap_or_else(|e| e.into_inner()));
        for worker in &workers {
            worker.thread().unpark();
        }
        for worker in workers {
            let _ = worker.join();
        }
    }
}

impl RocksDbAdapter {
    /// Replica observations are available even when application readiness is false.
    pub fn replica_status(&self) -> StorageResult<Option<mako_rocksdb::ReplicaStatus>> {
        if self.config.replication.is_none() {
            return Ok(None);
        }
        self.db
            .replica_status()
            .map(Some)
            .map_err(|e| self.map_error("replica_status", e))
    }
    pub fn is_replicated(&self) -> bool {
        self.config.replication.is_some()
    }

    pub(super) fn ensure_replica_serving(&self) -> StorageResult<()> {
        let Some(state) = &self.replica_state else {
            return Ok(());
        };
        if state.stopping.load(Ordering::Acquire) {
            return Err(StorageError::new(
                StorageErrorKind::Unavailable,
                "replica_shutdown",
                false,
                "replica is stopping",
            ));
        }
        let status = self
            .db
            .replica_status()
            .map_err(|e| self.map_error("replica_status", e))?;
        let prepared = self
            .initializing_term
            .unwrap_or_else(|| state.prepared_term.load(Ordering::Acquire));
        if prepared != 0 && status.healthy && status.serving && status.term == prepared {
            return Ok(());
        }
        Err(StorageError::new(
            StorageErrorKind::Unavailable,
            "replica_authority",
            true,
            "replica is not the recovered serving leader",
        ))
    }

    fn prepare_replica_term(&self, term: u64) -> StorageResult<()> {
        self.refuse_mutation_after_corruption("replica_recovery")?;
        for id in self.db.pending_transactions() {
            self.db
                .resolve(id)
                .map_err(|e| self.map_error("replica_resolve", e))?;
        }
        {
            let _exclusive = self.operation_lock.write().map_err(|_| {
                StorageError::invalid("replica_recovery", "operation lock unavailable")
            })?;
            self.ensure_replica_serving()?;
            self.accounting.reload_replica(
                &self.config.path,
                &self.replica_state.as_ref().expect("replica").stopping,
            )?;
        }
        futures::executor::block_on(crate::production::recover_all_sequencers(self))?;
        let status = self
            .db
            .check_authority(Duration::from_millis(500))
            .map_err(|e| self.map_error("replica_recovery", e))?;
        if status.term != term {
            return Err(StorageError::new(
                StorageErrorKind::Unavailable,
                "replica_recovery",
                true,
                "leadership changed during recovery",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwinding_recovery_revokes_admission() {
        let state = Arc::new(State::default());
        state.prepared_term.store(7, Ordering::Release);
        let watched = state.clone();
        let result = std::panic::catch_unwind(move || {
            let _lifetime = RecoveryLifetime(watched);
            panic!("injected recovery panic");
        });
        assert!(result.is_err());
        assert_eq!(state.prepared_term.load(Ordering::Acquire), 0);
        assert!(state.stopping.load(Ordering::Acquire));
    }
}
