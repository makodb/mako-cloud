use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use futures::executor::block_on;
use mako_api::{EnvironmentId, ProjectId, TenantScope};
use mako_audit::{
    ActorIdentity, AttributeValue, AuditCategory, AuditEvent, AuditOutcome, AuditStore,
    AuditStoreError, CorrelationId, RequestId, ResourceReference, SafeAttributes, SignalContext,
    SignalScope, TelemetryRedactor,
};
use mako_control_plane::{
    ActivityRecord, ControlAuditEvent, ControlAuditOutcome, ControlAuditSink, ControlKeyspace,
    OperatorAuditEvent, OperatorAuditOutcome, OperatorAuditSink, OperatorAuthenticationAuditAction,
    OperatorAuthenticationAuditEvent, OperatorAuthenticationAuditOutcome,
    OperatorAuthenticationAuditSink, team_audit_tenant,
};
use mako_storage::{
    AtomicWrite, CompareAndWriteResult, Durability, KeyCondition, KvAdapter, StorageError,
    StorageErrorKind, StorageResult, WriteBatch,
};

thread_local! {
    static ACTING_TOKEN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Runs a request made with an automation token so that everything it audits
/// names the token as well as the developer it acts for. A request is handled
/// start to finish on one thread (`with_developer` blocks on it), so the
/// marker covers exactly that request and is cleared when it ends.
pub(crate) fn acting_as_token<T>(token_id: &str, run: impl FnOnce() -> T) -> T {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let previous = self.0.take();
            ACTING_TOKEN.with(|cell| *cell.borrow_mut() = previous);
        }
    }
    let previous = ACTING_TOKEN.with(|cell| cell.replace(Some(token_id.to_owned())));
    let _reset = Reset(previous);
    run()
}

fn acting_token() -> Option<String> {
    ACTING_TOKEN.with(|cell| cell.borrow().clone())
}

struct PendingAudit {
    tenant: TenantScope,
    category: AuditCategory,
    event: AuditEvent,
    activity: ActivityRecord,
}

fn unavailable() -> StorageError {
    StorageError::new(
        StorageErrorKind::Unavailable,
        "control_audit",
        false,
        "required control audit is unavailable",
    )
}

/// Synchronous domain audit facade backed by the append-only control-plane store.
/// Domain APIs cannot accidentally proceed while an asynchronous audit write is
/// still outstanding, and readiness fails closed after any persistence failure.
pub(crate) struct PersistentControlAudit {
    store: AuditStore,
    redactor: TelemetryRedactor,
    projection_adapter: Arc<dyn KvAdapter>,
    healthy: AtomicBool,
}

impl PersistentControlAudit {
    pub(crate) fn new(
        store: AuditStore,
        redactor: TelemetryRedactor,
        projection_adapter: Arc<dyn KvAdapter>,
    ) -> Self {
        Self {
            store,
            redactor,
            projection_adapter,
            healthy: AtomicBool::new(true),
        }
    }

    pub(crate) fn healthy(&self) -> bool {
        self.healthy.load(Ordering::Acquire)
    }

    fn fail_closed(&self, stage: &'static str, reason: &str) {
        // Callers supply only fixed labels or AuditStoreError's safe Display;
        // never include event bodies, targets, actors, credentials, or panics.
        eprintln!("control_audit_failed stage={stage} reason={reason}");
        self.healthy.store(false, Ordering::Release);
    }

    fn persist<T: Send>(
        &self,
        stage: &'static str,
        mut write: impl FnMut() -> Result<T, AuditStoreError> + Send,
    ) -> Option<T> {
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                // The same immutable event / conditional projection is retried,
                // including when the prior commit succeeded but its reply failed.
                for attempt in 1..=3 {
                    match write() {
                        Ok(value) => return Ok(value),
                        Err(AuditStoreError::Storage(ref error))
                            if error.retryable && attempt < 3 =>
                        {
                            eprintln!(
                                "control_audit_retry stage={stage} attempt={attempt} storage_kind={:?}",
                                error.kind,
                            );
                            std::thread::sleep(std::time::Duration::from_millis(50 * attempt));
                        }
                        Err(error) => return Err(error),
                    }
                }
                unreachable!("the final attempt returns")
            }).join()
        });
        match result {
            Ok(Ok(value)) => Some(value),
            Ok(Err(error)) => {
                if let AuditStoreError::Storage(storage) = &error {
                    eprintln!(
                        "control_audit_storage_failed stage={stage} storage_kind={:?} retryable={}",
                        storage.kind, storage.retryable,
                    );
                }
                self.fail_closed(stage, &error.to_string());
                None
            }
            Err(_) => {
                self.fail_closed(stage, "worker_panicked");
                None
            }
        }
    }

    fn append(&self, tenant: &TenantScope, category: AuditCategory, event: AuditEvent) -> bool {
        self.persist("append", || {
            block_on(
                self.store
                    .append(tenant, category, event.clone(), &self.redactor),
            )
        })
        .is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn activity(
        source_event_id: &str,
        actor_id: &str,
        action: &str,
        target: &str,
        project_id: Option<ProjectId>,
        outcome: &str,
        at_unix_seconds: u64,
    ) -> ActivityRecord {
        let digest = event_digest(&[
            source_event_id,
            actor_id,
            action,
            target,
            outcome,
            &at_unix_seconds.to_string(),
        ]);
        let id = format!("evt_{}", &digest[..24]);
        let mut record = ActivityRecord {
            id: id.clone(),
            source_event_id: source_event_id.to_owned(),
            actor_id: actor_id.to_owned(),
            action: action.to_owned(),
            target: target.to_owned(),
            project_id,
            case_reference: None,
            outcome: outcome.to_owned(),
            at_unix_seconds,
            integrity: String::new(),
        };
        record.integrity = record.computed_integrity();
        record
    }

    // Reads, denials and effects owned by another service have no local
    // mutation. Retain their independent append and idempotent projection.
    fn record_one(&self, pending: Result<PendingAudit, AuditStoreError>) {
        let Ok(PendingAudit {
            tenant,
            category,
            event,
            activity,
        }) = pending
        else {
            self.fail_closed("prepare", "invalid_event");
            return;
        };
        if !self.append(&tenant, category, event) {
            return;
        }
        let Ok(key) = ControlKeyspace::operator_activity_key(
            activity.at_unix_seconds.max(1).saturating_mul(1_000),
            &activity.id,
        ) else {
            self.fail_closed("activity_key", "invalid_event");
            return;
        };
        let Ok(value) = serde_json::to_vec(&activity) else {
            self.fail_closed("activity_serialization", "invalid_event");
            return;
        };
        let mut batch = WriteBatch::new();
        batch.put(&key, &value);
        let write = AtomicWrite {
            conditions: vec![KeyCondition::Missing { key }],
            batch,
            durability: Durability::Sync,
        };
        self.persist("activity_write", || {
            block_on(self.projection_adapter.compare_and_write(write.clone()))
                .map_err(AuditStoreError::Storage)
                .and_then(|result| match result {
                    CompareAndWriteResult::Applied => Ok(()),
                    CompareAndWriteResult::Conflict { actual_value, .. }
                        if actual_value.as_deref() == Some(value.as_slice()) =>
                    {
                        Ok(())
                    }
                    CompareAndWriteResult::Conflict { .. } => Err(AuditStoreError::EventIdConflict),
                })
        });
    }

    async fn commit_audited(
        &self,
        adapter: &dyn KvAdapter,
        write: AtomicWrite,
        pending: Result<Vec<PendingAudit>, AuditStoreError>,
    ) -> StorageResult<CompareAndWriteResult> {
        if !self.healthy() {
            return Err(unavailable());
        }
        let events = pending.map_err(|error| {
            self.fail_closed("prepare", &error.to_string());
            unavailable()
        })?;
        if events.is_empty() {
            self.fail_closed("prepare", "missing_event");
            return Err(unavailable());
        }
        // Keep domain conditions first. A failed membership, idempotency or
        // other domain condition must reach the caller with its original index.
        // Only a race on appended conditions or a busy SQLite writer retries.
        for attempt in 1..=3 {
            let result = self.try_commit(adapter, write.clone(), &events).await;
            match result {
                Ok(CompareAndWriteResult::Conflict {
                    failed_condition, ..
                }) if failed_condition >= write.conditions.len() => {
                    if attempt < 3 {
                        continue;
                    }
                    self.fail_closed("commit", "audit_condition_conflict");
                }
                Ok(result) => return Ok(result),
                Err(AuditStoreError::Storage(ref error))
                    if error.retryable
                        && error.kind == StorageErrorKind::Timeout
                        && attempt < 3 =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50 * attempt));
                    continue;
                }
                Err(error) => self.fail_closed("commit", &error.to_string()),
            }
            return Err(unavailable());
        }
        unreachable!("the final attempt returns")
    }

    async fn try_commit(
        &self,
        adapter: &dyn KvAdapter,
        mut write: AtomicWrite,
        events: &[PendingAudit],
    ) -> Result<CompareAndWriteResult, AuditStoreError> {
        for pending in events {
            self.store
                .stage_append(
                    &mut write,
                    &pending.tenant,
                    pending.category,
                    pending.event.clone(),
                    &self.redactor,
                )
                .await?;
            pending.activity.stage(adapter, &mut write).await?;
        }
        Ok(adapter.compare_and_write(write).await?)
    }

    fn control(event: &ControlAuditEvent) -> Result<PendingAudit, AuditStoreError> {
        let via = acting_token();
        let (outcome, outcome_label) = match event.outcome {
            ControlAuditOutcome::Allowed => (AuditOutcome::Allowed, "allowed"),
            ControlAuditOutcome::Denied => (AuditOutcome::Denied, "denied"),
        };
        let digest = event_digest(&[
            event.organization_id.as_str(),
            event.actor_id.as_str(),
            event.action.as_str(),
            &event.target,
            outcome_label,
            via.as_deref().unwrap_or_default(),
            &event.at_unix_seconds.to_string(),
        ]);
        let tenant = tenant_from_control_target(&event.target)
            .or_else(|| team_audit_tenant(&event.organization_id))
            .ok_or(AuditStoreError::InvalidEvent)?;
        let mut audit = build_event(
            &tenant,
            event.organization_id.as_str(),
            ActorIdentity::Developer {
                actor_id: event.actor_id.as_str().to_owned(),
            },
            "control_resource",
            &digest,
            event.action.as_str(),
            outcome,
            event.at_unix_seconds,
        )
        .ok_or(AuditStoreError::InvalidEvent)?;
        // The stored resource is a digest; the target itself (the member,
        // invitation, or token acted on) is kept alongside when it is a plain
        // identifier, so the team's activity can say what was changed.
        audit.details = event_details(&event.target, via.as_deref());
        let activity = Self::activity(
            &audit.event_id,
            event.actor_id.as_str(),
            event.action.as_str(),
            &event.target,
            Some(tenant.project_id().clone()),
            outcome_label,
            event.at_unix_seconds,
        );
        Ok(PendingAudit {
            tenant,
            category: AuditCategory::Control,
            event: audit,
            activity,
        })
    }

    fn operator(event: &OperatorAuditEvent) -> Result<PendingAudit, AuditStoreError> {
        let (outcome, outcome_label) = match event.outcome {
            OperatorAuditOutcome::Allowed => (AuditOutcome::Allowed, "allowed"),
            OperatorAuditOutcome::Denied => (AuditOutcome::Denied, "denied"),
        };
        let digest = event_digest(&[
            event.operator_id.as_str(),
            event.action.as_str(),
            event.project_id.as_str(),
            &event.target,
            &event.reason,
            outcome_label,
            &event.at_unix_seconds.to_string(),
        ]);
        let tenant = project_audit_tenant(event.project_id.clone(), "operatoraudit")
            .ok_or(AuditStoreError::InvalidEvent)?;
        let audit = build_event(
            &tenant,
            event.project_id.as_str(),
            ActorIdentity::Operator {
                actor_id: event.operator_id.as_str().to_owned(),
                support_session_id: None,
            },
            "operator_resource",
            &digest,
            event.action.as_str(),
            outcome,
            event.at_unix_seconds,
        )
        .ok_or(AuditStoreError::InvalidEvent)?;
        let activity = Self::activity(
            &audit.event_id,
            event.operator_id.as_str(),
            event.action.as_str(),
            &event.target,
            Some(event.project_id.clone()),
            outcome_label,
            event.at_unix_seconds,
        );
        Ok(PendingAudit {
            tenant,
            category: AuditCategory::Operator,
            event: audit,
            activity,
        })
    }

    fn authentication(
        event: &OperatorAuthenticationAuditEvent,
    ) -> Result<PendingAudit, AuditStoreError> {
        let operator_id = event
            .operator_id
            .as_ref()
            .map(mako_control_plane::OperatorId::as_str);
        let action = match event.action {
            OperatorAuthenticationAuditAction::SignIn => "operator_password_signin",
            OperatorAuthenticationAuditAction::SignOut => "operator_password_signout",
            OperatorAuthenticationAuditAction::PasswordStepUp => "operator_password_step_up",
            OperatorAuthenticationAuditAction::SessionRevocation => {
                "operator_password_session_revocation"
            }
            OperatorAuthenticationAuditAction::EntitlementChange => "operator_entitlement_change",
            OperatorAuthenticationAuditAction::DeveloperRoleRepair => "developer_role_repair",
        };
        let (outcome, outcome_label) = match event.outcome {
            OperatorAuthenticationAuditOutcome::Allowed => (AuditOutcome::Allowed, "allowed"),
            OperatorAuthenticationAuditOutcome::Denied => (AuditOutcome::Denied, "denied"),
            OperatorAuthenticationAuditOutcome::Throttled => (AuditOutcome::Denied, "throttled"),
        };
        let digest = event_digest(&[
            operator_id.unwrap_or_default(),
            action,
            event.classification,
            outcome_label,
            &event.at_unix_seconds.to_string(),
        ]);
        // The display fallback is itself a valid operator ID.
        let operator_id = operator_id.unwrap_or("opr_anonymousauth");
        let tenant =
            synthetic_tenant(operator_id, "operatorauth").ok_or(AuditStoreError::InvalidEvent)?;
        let audit = build_event(
            &tenant,
            operator_id,
            ActorIdentity::Operator {
                actor_id: operator_id.to_owned(),
                support_session_id: None,
            },
            "operator_authentication",
            &digest,
            action,
            outcome,
            event.at_unix_seconds,
        )
        .ok_or(AuditStoreError::InvalidEvent)?;
        let activity = Self::activity(
            &audit.event_id,
            operator_id,
            action,
            event.classification,
            None,
            outcome_label,
            event.at_unix_seconds,
        );
        Ok(PendingAudit {
            tenant,
            category: AuditCategory::Operator,
            event: audit,
            activity,
        })
    }
}

#[async_trait::async_trait]
impl ControlAuditSink for PersistentControlAudit {
    fn record(&self, event: ControlAuditEvent) {
        self.record_one(Self::control(&event));
    }

    async fn commit(
        &self,
        adapter: &dyn KvAdapter,
        write: AtomicWrite,
        events: &[ControlAuditEvent],
    ) -> StorageResult<CompareAndWriteResult> {
        self.commit_audited(adapter, write, events.iter().map(Self::control).collect())
            .await
    }
}

#[async_trait::async_trait]
impl OperatorAuditSink for PersistentControlAudit {
    fn record(&self, event: OperatorAuditEvent) {
        self.record_one(Self::operator(&event));
    }

    async fn commit(
        &self,
        adapter: &dyn KvAdapter,
        write: AtomicWrite,
        events: &[OperatorAuditEvent],
    ) -> StorageResult<CompareAndWriteResult> {
        self.commit_audited(adapter, write, events.iter().map(Self::operator).collect())
            .await
    }
}

#[async_trait::async_trait]
impl OperatorAuthenticationAuditSink for PersistentControlAudit {
    fn record(&self, event: OperatorAuthenticationAuditEvent) {
        self.record_one(Self::authentication(&event));
    }

    async fn commit(
        &self,
        adapter: &dyn KvAdapter,
        write: AtomicWrite,
        events: &[OperatorAuthenticationAuditEvent],
    ) -> StorageResult<CompareAndWriteResult> {
        self.commit_audited(
            adapter,
            write,
            events.iter().map(Self::authentication).collect(),
        )
        .await
    }
}

#[allow(clippy::too_many_arguments)]
fn build_event(
    tenant: &TenantScope,
    organization_id: &str,
    actor: ActorIdentity,
    resource_kind: &str,
    digest: &str,
    action: &str,
    outcome: AuditOutcome,
    at_unix_seconds: u64,
) -> Option<AuditEvent> {
    let context = SignalContext::new(
        SignalScope::Tenant {
            tenant: tenant.clone(),
            organization_id: Some(organization_id.to_owned()),
        },
        actor,
        ResourceReference::new(resource_kind, format!("res_{}", &digest[..32])).ok()?,
        RequestId::parse(format!("req_{}", &digest[..32])).ok()?,
        CorrelationId::parse(format!("cor_{}", &digest[..32])).ok()?,
        None,
    )
    .ok()?;
    Some(AuditEvent {
        context,
        event_id: format!("evt_{}", &digest[16..48]),
        occurred_at_unix_milliseconds: at_unix_seconds.max(1).saturating_mul(1_000),
        action: action.to_owned(),
        outcome,
        reason_code: match outcome {
            AuditOutcome::Allowed => "allowed",
            AuditOutcome::Denied => "denied",
            AuditOutcome::Failed => "failed",
        }
        .to_owned(),
        details: SafeAttributes::default(),
    })
}

fn synthetic_tenant(scope: &str, environment: &str) -> Option<TenantScope> {
    let scope_digest = blake3::hash(scope.as_bytes()).to_hex().to_string();
    Some(TenantScope::new(
        ProjectId::parse(format!("prj_{}", &scope_digest[..16])).ok()?,
        EnvironmentId::parse(format!("env_{environment}")).ok()?,
    ))
}

fn tenant_from_control_target(target: &str) -> Option<TenantScope> {
    let mut segments = target.split('/');
    let project = ProjectId::parse(segments.next()?.to_owned()).ok()?;
    let environment = EnvironmentId::parse(segments.next()?.to_owned()).ok()?;
    Some(TenantScope::new(project, environment))
}

fn project_audit_tenant(project: ProjectId, environment: &str) -> Option<TenantScope> {
    Some(TenantScope::new(
        project,
        EnvironmentId::parse(format!("env_{environment}")).ok()?,
    ))
}

/// `{"target": ...}` for an identifier-shaped target; nothing for anything
/// else, an email address above all, which a refused invitation records.
fn plain_identifier(value: &str) -> bool {
    (1..=200).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'/' | b'.'))
}

/// `target=` names what was acted on when it is a plain identifier, and
/// `via=` the automation token a request was made with: without it a CI
/// deploy read as the token's creator acting in person.
fn event_details(target: &str, via: Option<&str>) -> SafeAttributes {
    let mut pairs = Vec::with_capacity(2);
    if plain_identifier(target) {
        pairs.push(("target".to_owned(), AttributeValue::Text(target.to_owned())));
    }
    if let Some(token) = via.filter(|token| plain_identifier(token)) {
        pairs.push(("via".to_owned(), AttributeValue::Text(token.to_owned())));
    }
    SafeAttributes::try_from_iter(pairs).unwrap_or_default()
}

fn event_digest(parts: &[&str]) -> String {
    let mut hasher = blake3::Hasher::new_derive_key("mako/control-plane/audit-event-id/v1");
    for part in parts {
        hasher.update(&(part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

impl std::fmt::Debug for PersistentControlAudit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PersistentControlAudit")
            .field("healthy", &self.healthy())
            .finish_non_exhaustive()
    }
}

pub(crate) type SharedControlAudit = Arc<PersistentControlAudit>;

#[cfg(test)]
mod tests {
    use super::*;

    use mako_audit::{AuditStoreConfig, CursorSigningKey};
    use mako_storage::{
        FailurePoint, MemoryAdapter, SqliteAdapter, SqliteConfig, StorageError, StorageErrorKind,
        TransactionMode,
    };
    use std::{
        num::NonZeroUsize,
        time::{Duration, Instant},
    };

    fn fixture() -> (
        PersistentControlAudit,
        MemoryAdapter,
        SqliteAdapter,
        tempfile::TempDir,
    ) {
        let directory = tempfile::tempdir().expect("tempdir");
        let mut config = SqliteConfig::new(directory.path().join("control.sqlite3"), "audit-tests");
        config.create_if_missing = true;
        config.busy_timeout = Duration::from_millis(5);
        config.disk_warning_free_bytes = 2;
        config.disk_critical_free_bytes = 1;
        let projection = SqliteAdapter::open(config).expect("SQLite");
        let adapter = MemoryAdapter::new();
        let store = AuditStore::new(
            Arc::new(adapter.clone()),
            AuditStoreConfig {
                durability: Durability::Memory,
                retention_milliseconds: 100_000,
                maximum_page_records: NonZeroUsize::new(10).unwrap(),
                maximum_export_records: NonZeroUsize::new(10).unwrap(),
                maximum_examined_records: NonZeroUsize::new(10).unwrap(),
                cursor_signing_key: CursorSigningKey::new([7; 32]),
            },
        )
        .expect("audit store");
        (
            PersistentControlAudit::new(
                store,
                TelemetryRedactor::new(Vec::<String>::new()).unwrap(),
                Arc::new(projection.clone()),
            ),
            adapter,
            projection,
            directory,
        )
    }

    fn event() -> ControlAuditEvent {
        ControlAuditEvent {
            organization_id: mako_control_plane::OrganizationId::parse("org_audittest").unwrap(),
            actor_id: mako_control_plane::DeveloperIdentityId::parse("dev_audittest").unwrap(),
            action: mako_control_plane::ControlAuditAction::CollectionRead,
            target: "prj_audittest/env_audittest/collection".to_owned(),
            outcome: ControlAuditOutcome::Allowed,
            at_unix_seconds: 10,
        }
    }

    fn busy() -> StorageError {
        StorageError::new(
            StorageErrorKind::Timeout,
            "compare_and_write",
            true,
            "control storage is temporarily busy",
        )
    }

    #[test]
    fn busy_or_uncertain_mutations_retry_the_whole_batch_and_fail_closed_at_the_bound() {
        for (point, failures) in [
            (FailurePoint::BeforeCommit, 2),
            (FailurePoint::BeforeCommit, 3),
            (FailurePoint::AfterCommit, 1),
        ] {
            let (audit, adapter, _projection, _directory) = fixture();
            for _ in 0..failures {
                adapter.fail_next(point, busy()).unwrap();
            }
            let commit = || {
                let mut batch = WriteBatch::new();
                batch.put(b"business", b"updated");
                let mut update = event();
                update.action = mako_control_plane::ControlAuditAction::OrganizationUpdate;
                block_on(ControlAuditSink::commit(
                    &audit,
                    &adapter,
                    AtomicWrite::unconditional(batch, Durability::Memory),
                    &[update],
                ))
            };
            if failures == 3 {
                assert_eq!(commit().unwrap_err().kind, StorageErrorKind::Unavailable);
                assert!(!audit.healthy());
                assert_eq!(commit().unwrap_err().kind, StorageErrorKind::Unavailable);
                assert!(adapter.dump().unwrap().is_empty());
            } else {
                assert_eq!(commit().unwrap(), CompareAndWriteResult::Applied);
                assert!(audit.healthy());
                // The mutation, event, ID and activity all landed exactly once.
                assert_eq!(adapter.dump().unwrap().len(), 4);
                assert_eq!(
                    block_on(adapter.get(b"business")).unwrap(),
                    Some(b"updated".to_vec())
                );
            }
        }
    }

    #[test]
    fn audit_retries_transient_and_uncertain_commits_without_duplicate_events() {
        for point in [FailurePoint::BeforeCommit, FailurePoint::AfterCommit] {
            let (audit, adapter, projection, _directory) = fixture();
            adapter.fail_next(point, busy()).unwrap();
            ControlAuditSink::record(&audit, event());
            assert!(audit.healthy());
            // One event plus its immutable ID index, and exactly one activity.
            assert_eq!(adapter.dump().unwrap().len(), 2);
            assert_eq!(
                block_on(
                    projection.count_keys(ControlKeyspace::operator_activity_range().unwrap())
                )
                .unwrap(),
                1
            );
            ControlAuditSink::record(&audit, event());
            assert!(audit.healthy());
            assert_eq!(adapter.dump().unwrap().len(), 2);
            assert_eq!(
                block_on(
                    projection.count_keys(ControlKeyspace::operator_activity_range().unwrap())
                )
                .unwrap(),
                1
            );
        }
    }

    #[test]
    fn exhausted_audit_retries_remain_fail_closed_after_storage_recovers() {
        let (audit, adapter, projection, _directory) = fixture();
        for _ in 0..3 {
            adapter
                .fail_next(FailurePoint::BeforeCommit, busy())
                .unwrap();
        }
        ControlAuditSink::record(&audit, event());
        assert!(!audit.healthy());
        assert!(adapter.dump().unwrap().is_empty());
        assert_eq!(
            block_on(projection.count_keys(ControlKeyspace::operator_activity_range().unwrap()))
                .unwrap(),
            0
        );
        ControlAuditSink::record(&audit, event());
        assert!(
            !audit.healthy(),
            "later success must not erase a lost audit event"
        );
    }

    #[test]
    fn non_retryable_audit_failure_is_not_retried() {
        let (audit, adapter, _projection, _directory) = fixture();
        adapter
            .fail_next(
                FailurePoint::BeforeCommit,
                StorageError::new(
                    StorageErrorKind::Corruption,
                    "compare_and_write",
                    false,
                    "corrupt",
                ),
            )
            .unwrap();
        ControlAuditSink::record(&audit, event());
        assert!(!audit.healthy());
        assert!(adapter.dump().unwrap().is_empty());
    }

    #[test]
    fn activity_retries_real_sqlite_contention() {
        let (audit, adapter, projection, _directory) = fixture();
        let transaction =
            block_on(projection.begin_transaction(TransactionMode::Serializable)).unwrap();
        std::thread::scope(|scope| {
            let pending = scope.spawn(|| ControlAuditSink::record(&audit, event()));
            let started = Instant::now();
            while projection.health_signals().unwrap().busy_failures == 0 {
                assert!(
                    started.elapsed() < Duration::from_secs(3),
                    "writer must encounter held SQLite lock"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(transaction);
            pending.join().unwrap();
        });
        assert!(audit.healthy());
        assert_eq!(adapter.dump().unwrap().len(), 2);
        assert_eq!(
            block_on(projection.count_keys(ControlKeyspace::operator_activity_range().unwrap()))
                .unwrap(),
            1
        );
    }

    #[test]
    fn conflicting_activity_content_fails_closed() {
        let (audit, _adapter, projection, _directory) = fixture();
        ControlAuditSink::record(&audit, event());
        let range = ControlKeyspace::operator_activity_range().unwrap();
        let rows = block_on(projection.scan(mako_storage::ScanRequest {
            range,
            direction: mako_storage::ScanDirection::Forward,
            limit: NonZeroUsize::new(10).unwrap(),
        }))
        .unwrap();
        let mut batch = WriteBatch::new();
        batch.put(&rows[0].key, b"different content");
        block_on(projection.write(batch, Durability::Sync)).unwrap();
        ControlAuditSink::record(&audit, event());
        assert!(!audit.healthy());
        assert_eq!(
            block_on(projection.get(&rows[0].key)).unwrap().unwrap(),
            b"different content"
        );
    }

    #[test]
    fn team_events_stay_under_the_tenant_they_were_always_stored_under() {
        // Events written before the tenant had a shared definition must stay
        // readable as the team's activity.
        let team = mako_control_plane::OrganizationId::parse("org_websiteteam").expect("team");
        assert_eq!(
            team_audit_tenant(&team),
            synthetic_tenant(team.as_str(), "controlaudit")
        );
    }

    #[test]
    fn identifier_targets_are_kept_and_email_addresses_are_not() {
        let target_details = |target: &str| event_details(target, None);
        let kept = target_details("dev_jordanteam");
        assert_eq!(
            kept.get("target"),
            Some(&AttributeValue::Text("dev_jordanteam".to_owned()))
        );
        assert!(
            target_details("prj_example/env_example/Audit")
                .get("target")
                .is_some()
        );
        assert!(target_details("jordan@example.test").is_empty());
        assert!(target_details("").is_empty());
        assert!(target_details(&"a".repeat(201)).is_empty());
    }

    #[test]
    fn a_request_made_with_a_token_names_it_in_what_it_audits() {
        assert_eq!(acting_token(), None);
        let seen = acting_as_token("atm_ci000001", || {
            event_details(
                "prj_example/env_example/todo-stats",
                acting_token().as_deref(),
            )
        });
        assert_eq!(
            seen.get("via"),
            Some(&AttributeValue::Text("atm_ci000001".to_owned()))
        );
        assert!(seen.get("target").is_some());
        // The marker ends with the request, even one that panics.
        assert_eq!(acting_token(), None);
        let _ = std::panic::catch_unwind(|| {
            acting_as_token("atm_ci000002", || panic!("request failed"))
        });
        assert_eq!(acting_token(), None);
        assert!(event_details("dev_jordanteam", None).get("via").is_none());
    }

    #[test]
    fn tenant_scoped_control_targets_retain_the_real_project_environment() {
        let tenant =
            tenant_from_control_target("prj_example00/env_example00/functions").expect("tenant");
        assert_eq!(tenant.project_id().as_str(), "prj_example00");
        assert_eq!(tenant.environment_id().as_str(), "env_example00");
        assert!(tenant_from_control_target("org_example00/invitations").is_none());
    }
}

#[cfg(test)]
mod atomic_tests;
