//! Application recovery belongs to each leadership term, not process startup.
use super::*;
use mako_rocksdb::replica_admission::{self, Gate, RecoveryEffects};
use std::sync::atomic::AtomicBool;

pub(super) struct State {
    gate: Mutex<Gate>,
    stopping: Arc<AtomicBool>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            gate: Mutex::new(Gate::empty()),
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }
}
impl State {
    fn gate(&self) -> std::sync::MutexGuard<'_, Gate> {
        let mut gate = self.gate.lock().unwrap_or_else(|poison| {
            let mut gate = poison.into_inner();
            gate.stop();
            gate
        });
        if self.stopping.load(Ordering::Acquire) {
            gate.stop();
        }
        gate
    }
    pub(super) fn view(
        self: &Arc<Self>,
        db: &OptimisticTransactionDB,
        recovery: Option<u64>,
    ) -> Arc<OptimisticTransactionDB> {
        let state = self.clone();
        Arc::new(db.with_transaction_admission(Arc::new(move |authority| {
            if state.gate().allows(authority, recovery) {
                Ok(())
            } else {
                Err(RocksError::new(
                    RocksErrorKind::TryAgain,
                    "application recovery does not admit this transaction term",
                ))
            }
        })))
    }
}
pub(super) struct Owner {
    stop: Arc<AtomicBool>,
    workers: Mutex<Vec<thread::JoinHandle<()>>>,
}
struct RecoveryLifetime(Arc<State>);
impl Drop for RecoveryLifetime {
    fn drop(&mut self) {
        self.0.stopping.store(true, Ordering::Release);
        self.0.gate().stop();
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
                let application_db = worker_adapter.db.clone();
                while !stopping.load(Ordering::Acquire) {
                    let observed = worker_adapter
                        .db
                        .check_authority(Duration::from_millis(500));
                    let prepared_term = state.gate().prepared_term();
                    match observed {
                        Ok(status)
                            if status.term != prepared_term
                                || !worker_adapter.db.pending_transactions().is_empty() =>
                        {
                            if !state.gate().start(status.term) {
                                continue;
                            }
                            worker_adapter.initializing_term = Some(status.term);
                            worker_adapter.db = state.view(&application_db, Some(status.term));
                            let prepared = worker_adapter.prepare_replica_term(status.term);
                            worker_adapter.db = application_db.clone();
                            worker_adapter.initializing_term = None;
                            state.gate().finish(status.term, prepared);
                        }
                        Ok(_) => (),
                        Err(_) => {
                            state.gate().revoke();
                        }
                    }
                    thread::park_timeout(Duration::from_millis(200));
                }
                state.gate().revoke();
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
    /// Includes the group identity and log of a single server. Observations
    /// are also available while application readiness is false.
    pub fn replica_status(&self) -> StorageResult<Option<mako_rocksdb::ReplicaStatus>> {
        self.db
            .replica_status()
            .map(|status| status.group_id.is_some().then_some(status))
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
        if status.healthy
            && status.serving
            && state
                .gate()
                .allows(Some(status.term), self.initializing_term)
        {
            return Ok(());
        }
        Err(StorageError::new(
            StorageErrorKind::Unavailable,
            "replica_authority",
            true,
            "replica is not the recovered serving leader",
        ))
    }

    fn prepare_replica_term(&self, term: u64) -> bool {
        replica_admission::recover(
            &mut Recovery {
                adapter: self,
                exclusive: None,
            },
            term,
        )
    }
}

/// The verified driver owns ordering; these effects retain the operation lock
/// through pending-decision resolution and accounting reload. Sequencer repair
/// uses the private term-bound DB view after that lock is released.
struct Recovery<'a> {
    adapter: &'a RocksDbAdapter,
    exclusive: Option<std::sync::RwLockWriteGuard<'a, ()>>,
}
impl RecoveryEffects for Recovery<'_> {
    fn resolve(&mut self) -> bool {
        let adapter = self.adapter;
        if adapter
            .refuse_mutation_after_corruption("replica_recovery")
            .is_err()
        {
            return false;
        }
        let Ok(lock) = adapter.operation_lock.write() else {
            return false;
        };
        self.exclusive = Some(lock);
        adapter
            .db
            .pending_transactions()
            .into_iter()
            .all(|id| adapter.db.resolve(id).is_ok())
    }
    fn reload(&mut self) -> bool {
        let adapter = self.adapter;
        let ok = adapter
            .ensure_replica_serving()
            .and_then(|()| {
                adapter.accounting.reload_replica(
                    adapter.db.clone(),
                    &adapter.config.path,
                    &adapter.replica_state.as_ref().expect("replica").stopping,
                )
            })
            .is_ok();
        self.exclusive = None;
        ok
    }
    fn sequencers(&mut self) -> bool {
        futures::executor::block_on(crate::production::recover_all_sequencers(self.adapter)).is_ok()
    }
    fn authority(&mut self) -> Option<u64> {
        if !self.adapter.db.pending_transactions().is_empty() {
            return None;
        }
        self.adapter
            .db
            .check_authority(Duration::from_millis(500))
            .ok()
            .map(|s| s.term)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unwinding_recovery_revokes_admission() {
        let state = Arc::new(State::default());
        state.gate().start(7);
        state.gate().finish(7, true);
        let watched = state.clone();
        let result = std::panic::catch_unwind(move || {
            let _lifetime = RecoveryLifetime(watched);
            panic!("injected recovery panic");
        });
        assert!(result.is_err());
        assert_eq!(state.gate().prepared_term(), 0);
        assert!(state.stopping.load(Ordering::Acquire));
    }
}
