//! A request-scoped handle for a repository mutation. The event travels with
//! the write even when the repository lives in another crate (e.g. policy).
//! No shared mutable request state, and no transaction held over external I/O.
use std::sync::Arc;

use async_trait::async_trait;
use mako_storage::{
    AdapterCapabilities, AtomicWrite, CompareAndWriteResult, Durability, HealthReport, KeyRange,
    KeyValue, KvAdapter, KvSnapshot, KvTransaction, ScanRequest, StorageError, StorageResult,
    TransactionMode, WriteBatch,
};

use crate::{
    ControlAuditEvent, ControlAuditSink, DeletionAuditEvent, DeletionAuditSink, OperatorAuditEvent,
    OperatorAuditSink, OperatorAuthenticationAuditEvent, OperatorAuthenticationAuditSink,
};

pub(crate) enum Audit {
    Control(Arc<dyn ControlAuditSink>, Vec<ControlAuditEvent>),
    Operator(Arc<dyn OperatorAuditSink>, OperatorAuditEvent),
    Authentication(
        Arc<dyn OperatorAuthenticationAuditSink>,
        OperatorAuthenticationAuditEvent,
    ),
    Deletion(Arc<dyn DeletionAuditSink>, DeletionAuditEvent),
}

impl Audit {
    pub(crate) fn control(sink: &Arc<dyn ControlAuditSink>, event: ControlAuditEvent) -> Self {
        Self::Control(sink.clone(), vec![event])
    }

    pub(crate) fn on(self, adapter: &Arc<dyn KvAdapter>) -> Arc<dyn KvAdapter> {
        Arc::new(AuditedAdapter {
            adapter: adapter.clone(),
            audit: self,
        })
    }

    pub(crate) async fn commit(
        &self,
        adapter: &dyn KvAdapter,
        write: AtomicWrite,
    ) -> StorageResult<CompareAndWriteResult> {
        match self {
            Self::Control(sink, events) => sink.commit(adapter, write, events).await,
            Self::Operator(sink, event) => {
                sink.commit(adapter, write, std::slice::from_ref(event))
                    .await
            }
            Self::Authentication(sink, event) => {
                sink.commit(adapter, write, std::slice::from_ref(event))
                    .await
            }
            Self::Deletion(sink, event) => {
                sink.commit(adapter, write, std::slice::from_ref(event))
                    .await
            }
        }
    }
}

struct AuditedAdapter {
    adapter: Arc<dyn KvAdapter>,
    audit: Audit,
}

#[async_trait]
impl KvAdapter for AuditedAdapter {
    async fn compare_and_write(&self, write: AtomicWrite) -> StorageResult<CompareAndWriteResult> {
        self.audit.commit(self.adapter.as_ref(), write).await
    }

    async fn write(&self, batch: WriteBatch, durability: Durability) -> StorageResult<()> {
        match self
            .compare_and_write(AtomicWrite::unconditional(batch, durability))
            .await?
        {
            CompareAndWriteResult::Applied => Ok(()),
            CompareAndWriteResult::Conflict { .. } => Err(StorageError::invalid(
                "audit",
                "unexpected conflict on unconditional write",
            )),
        }
    }

    async fn begin_transaction(&self, _: TransactionMode) -> StorageResult<Box<dyn KvTransaction>> {
        Err(StorageError::unsupported(
            "audit",
            "audited writes require an atomic batch",
        ))
    }

    fn accepts_requests(&self) -> bool {
        self.adapter.accepts_requests()
    }
    fn is_replicated(&self) -> bool {
        self.adapter.is_replicated()
    }
    fn capabilities(&self) -> AdapterCapabilities {
        self.adapter.capabilities()
    }
    async fn get(&self, key: &[u8]) -> StorageResult<Option<Vec<u8>>> {
        self.adapter.get(key).await
    }
    async fn scan(&self, request: ScanRequest) -> StorageResult<Vec<KeyValue>> {
        self.adapter.scan(request).await
    }
    async fn snapshot(&self) -> StorageResult<Box<dyn KvSnapshot>> {
        self.adapter.snapshot().await
    }
    async fn count_keys(&self, range: KeyRange) -> StorageResult<u64> {
        self.adapter.count_keys(range).await
    }
    async fn stored_bytes(&self, range: KeyRange) -> StorageResult<u64> {
        self.adapter.stored_bytes(range).await
    }
    async fn sample_stored_bytes(&self, range: KeyRange) -> StorageResult<Option<u64>> {
        self.adapter.sample_stored_bytes(range).await
    }
    async fn health(&self) -> StorageResult<HealthReport> {
        self.adapter.health().await
    }
}

// Only test observers record a notification after the test adapter commits.
// Every production sink has to provide its own atomic commit implementation.
#[cfg(test)]
pub(crate) trait Observer<E>: Send + Sync {
    fn record(&self, event: E);
}

#[cfg(test)]
pub(crate) async fn observe<E: Clone>(
    adapter: &dyn KvAdapter,
    write: AtomicWrite,
    events: &[E],
    record: impl Fn(E),
) -> StorageResult<CompareAndWriteResult> {
    let result = adapter.compare_and_write(write).await?;
    if result == CompareAndWriteResult::Applied {
        for event in events {
            record(event.clone());
        }
    }
    Ok(result)
}

#[cfg(test)]
macro_rules! observer_sink {
    ($sink:ident, $event:ident) => {
        #[async_trait]
        impl<T: Observer<$event>> $sink for T {
            fn record(&self, event: $event) {
                Observer::record(self, event);
            }

            async fn commit(
                &self,
                adapter: &dyn KvAdapter,
                write: AtomicWrite,
                events: &[$event],
            ) -> StorageResult<CompareAndWriteResult> {
                observe(adapter, write, events, |event| {
                    Observer::record(self, event)
                })
                .await
            }
        }
    };
}

#[cfg(test)]
observer_sink!(ControlAuditSink, ControlAuditEvent);
#[cfg(test)]
observer_sink!(OperatorAuditSink, OperatorAuditEvent);
#[cfg(test)]
observer_sink!(
    OperatorAuthenticationAuditSink,
    OperatorAuthenticationAuditEvent
);
#[cfg(test)]
observer_sink!(DeletionAuditSink, DeletionAuditEvent);
