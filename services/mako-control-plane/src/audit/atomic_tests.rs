//! Abort SQLite at the former gap, after executing a domain operation and
//! before inserting its event, guard or activity. Inspect committed bytes
//! through a second connection, independently of the adapter and audit query.
use std::num::NonZeroUsize;

use mako_audit::{AuditStoreConfig, CursorSigningKey};
use mako_control_plane::{
    ControlAuditAction, DeveloperIdentityId, DeveloperPrincipal, NewProject, OperatorAuditAction,
    OperatorId, OrganizationId, OrganizationService, OrganizationServiceError, OrganizationStore,
    OrganizationStoreError, ProjectEnvironmentService, ProjectStore, ProjectStoreError,
};
use mako_storage::{SqliteAdapter, SqliteConfig};
use rusqlite::Connection;

use super::*;

const DETAIL: &str = "mako:audit:event:v1";
const GUARD: &str = "mako:audit:id:v1";
const ACTIVITY: &str = "control/operator-control-center/v1/activity";

struct Database {
    db: Connection,
    adapter: Arc<SqliteAdapter>,
    _directory: tempfile::TempDir,
}

impl Database {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("audit.sqlite3");
        let mut config = SqliteConfig::new(&path, "atomic-audit");
        config.create_if_missing = true;
        config.disk_warning_free_bytes = 2;
        config.disk_critical_free_bytes = 1;
        let adapter = Arc::new(SqliteAdapter::open(config).unwrap());
        Self {
            db: Connection::open(path).unwrap(),
            adapter,
            _directory: directory,
        }
    }

    fn sink(&self) -> Arc<PersistentControlAudit> {
        let limit = NonZeroUsize::new(100).unwrap();
        let store = AuditStore::new(
            self.adapter.clone(),
            AuditStoreConfig {
                durability: Durability::Sync,
                retention_milliseconds: 1_000_000,
                maximum_page_records: limit,
                maximum_export_records: limit,
                maximum_examined_records: limit,
                cursor_signing_key: CursorSigningKey::new([7; 32]),
            },
        )
        .unwrap();
        Arc::new(PersistentControlAudit::new(
            store,
            TelemetryRedactor::new(Vec::<String>::new()).unwrap(),
            self.adapter.clone(),
        ))
    }

    fn rows(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.db
            .prepare("SELECT key, value FROM mako_kv ORDER BY key")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn count(&self, domain: &str) -> i64 {
        self.db
            .query_row(
                "SELECT count(*) FROM mako_kv WHERE instr(key, CAST(? AS BLOB)) > 0",
                [domain],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn abort_insert(&self, domain: &str, when: &str) {
        self.db
            .execute_batch(&format!(
                "CREATE TRIGGER reject_audit BEFORE INSERT ON mako_kv
             WHEN instr(NEW.key, CAST('{domain}' AS BLOB)) > 0 AND ({when})
             BEGIN SELECT RAISE(ABORT, 'required audit failed'); END;"
            ))
            .unwrap();
    }

    fn teams(&self, sink: Arc<PersistentControlAudit>) -> OrganizationService {
        OrganizationService::new(
            OrganizationStore::new(self.adapter.clone(), Durability::Sync).unwrap(),
            sink,
        )
    }
}

fn actor() -> DeveloperPrincipal {
    DeveloperPrincipal::for_local_bootstrap(
        DeveloperIdentityId::parse("dev_audit000").unwrap(),
        "owner@example.test",
    )
}

fn team() -> OrganizationId {
    OrganizationId::parse("org_audit000").unwrap()
}

fn write() -> AtomicWrite {
    let mut batch = WriteBatch::new();
    batch.put(b"business", b"changed");
    batch.put(b"secondary", b"index");
    AtomicWrite {
        conditions: vec![KeyCondition::Missing {
            key: b"business".to_vec(),
        }],
        batch,
        durability: Durability::Sync,
    }
}

#[test]
fn team_creation_rolls_back_at_each_audit_insert_and_stays_closed() {
    for domain in [DETAIL, GUARD, ACTIVITY] {
        let storage = Database::new();
        let sink = storage.sink();
        let service = storage.teams(sink.clone());
        storage.abort_insert(domain, "(SELECT count(*) FROM mako_kv) >= 3");
        let before = storage.rows();
        let create = || block_on(service.create_organization(&actor(), team(), "Owners", 10));
        for _ in 0..2 {
            assert!(
                matches!(
                    create(),
                    Err(OrganizationServiceError::Store(
                        OrganizationStoreError::Storage(StorageError {
                            kind: StorageErrorKind::Unavailable,
                            ..
                        })
                    ))
                ),
                "failure at {domain}"
            );
            assert!(!sink.healthy());
            assert_eq!(storage.rows(), before, "failure at {domain}");
            storage
                .db
                .execute_batch("DROP TRIGGER IF EXISTS reject_audit")
                .unwrap();
        }
        // Reopening the sink allows the same request to commit in full.
        block_on(
            storage
                .teams(storage.sink())
                .create_organization(&actor(), team(), "Owners", 10),
        )
        .unwrap();
        for prefix in [DETAIL, GUARD, ACTIVITY] {
            assert_eq!(storage.count(prefix), 1);
        }
    }
}

#[test]
fn invitation_consumption_demotion_and_removal_roll_back_including_owner_indexes() {
    use mako_control_plane::{InvitationId, NewInvitation, OrganizationRole};

    let storage = Database::new();
    let service = storage.teams(storage.sink());
    let owner = actor();
    let other = DeveloperPrincipal::for_local_bootstrap(
        DeveloperIdentityId::parse("dev_other000").unwrap(),
        "other@example.test",
    );
    block_on(service.create_organization(&owner, team(), "Owners", 1)).unwrap();
    let invitation = block_on(service.invite(
        &owner,
        NewInvitation {
            id: InvitationId::parse("inv_owner000").unwrap(),
            organization_id: team(),
            normalized_email: other.normalized_email().to_owned(),
            role: OrganizationRole::Owner,
            created_at_unix_seconds: 2,
            expires_at_unix_seconds: 100,
        },
    ))
    .unwrap();
    let accept = |service: &OrganizationService| {
        block_on(service.accept_invitation(
            &other,
            invitation.invitation.id(),
            &invitation.token,
            3,
        ))
    };
    for action in [
        ControlAuditAction::InvitationAccept,
        ControlAuditAction::MembershipUpdate,
        ControlAuditAction::MembershipDelete,
    ] {
        let before = storage.rows();
        storage.abort_insert(ACTIVITY, "1");
        let sink = storage.sink();
        let failing = storage.teams(sink.clone());
        let result = match action {
            ControlAuditAction::InvitationAccept => accept(&failing).map(drop),
            ControlAuditAction::MembershipUpdate => block_on(failing.change_membership_role(
                &owner,
                &team(),
                other.identity_id(),
                OrganizationRole::Viewer,
                4,
            ))
            .map(drop),
            ControlAuditAction::MembershipDelete => {
                block_on(failing.remove_membership(&owner, &team(), other.identity_id(), 5))
            }
            _ => unreachable!(),
        };
        assert!(
            matches!(
                result,
                Err(OrganizationServiceError::Store(
                    OrganizationStoreError::Storage(StorageError {
                        kind: StorageErrorKind::Unavailable,
                        ..
                    })
                ))
            ),
            "{action:?}: {result:?}"
        );
        assert!(!sink.healthy());
        assert_eq!(storage.rows(), before, "{action:?}");
        storage
            .db
            .execute_batch("DROP TRIGGER reject_audit")
            .unwrap();
        if action == ControlAuditAction::InvitationAccept {
            assert_eq!(accept(&service).unwrap().role(), OrganizationRole::Owner);
        }
    }
    block_on(service.remove_membership(&owner, &team(), other.identity_id(), 5)).unwrap();
    assert!(matches!(
        block_on(service.remove_membership(&owner, &team(), owner.identity_id(), 6)),
        Err(OrganizationServiceError::LastOwner)
    ));
    for domain in [DETAIL, GUARD, ACTIVITY] {
        assert_eq!(storage.count(domain), 4);
    }
}

#[test]
fn token_rotation_keeps_the_original_and_does_not_issue_a_replacement_when_audit_fails() {
    use mako_control_plane::{
        AutomationPermission, AutomationScope, AutomationTokenId, AutomationTokenService,
        TokenServiceError,
    };
    let storage = Database::new();
    let tokens = AutomationTokenService::new(storage.adapter.clone(), Durability::Sync).unwrap();
    let id = AutomationTokenId::parse("atm_current0").unwrap();
    let replacement = AutomationTokenId::parse("atm_replace0").unwrap();
    let scope =
        AutomationScope::new(team(), None, None, [AutomationPermission::ProjectRead]).unwrap();
    let issue = |tokens: &AutomationTokenService| {
        block_on(tokens.issue(
            id.clone(),
            "test",
            scope.clone(),
            actor().identity_id().clone(),
            1,
            100,
        ))
    };
    for action in [
        ControlAuditAction::AutomationTokenCreate,
        ControlAuditAction::AutomationTokenRotate,
        ControlAuditAction::AutomationTokenRevoke,
    ] {
        let before = storage.rows();
        storage.abort_insert(GUARD, "1");
        let sink: Arc<dyn ControlAuditSink> = storage.sink();
        let failing = tokens.audited(&sink, control(action));
        let result = match action {
            ControlAuditAction::AutomationTokenCreate => issue(&failing).map(drop),
            ControlAuditAction::AutomationTokenRotate => {
                block_on(failing.rotate(&id, replacement.clone(), 2, 101)).map(drop)
            }
            ControlAuditAction::AutomationTokenRevoke => block_on(failing.revoke(&id, 3)).map(drop),
            _ => unreachable!(),
        };
        assert!(
            matches!(
                result,
                Err(TokenServiceError::Storage(StorageError {
                    kind: StorageErrorKind::Unavailable,
                    ..
                }))
            ),
            "{action:?}: {result:?}"
        );
        assert_eq!(storage.rows(), before, "{action:?}");
        storage
            .db
            .execute_batch("DROP TRIGGER reject_audit")
            .unwrap();
        if action == ControlAuditAction::AutomationTokenCreate {
            let sink: Arc<dyn ControlAuditSink> = storage.sink();
            issue(&tokens.audited(&sink, control(action))).unwrap();
        }
    }
    assert!(block_on(tokens.get_token(&replacement)).unwrap().is_none());
    assert!(
        block_on(tokens.get_token(&id))
            .unwrap()
            .unwrap()
            .revoked_at_unix_seconds()
            .is_none()
    );
}

#[test]
fn transfer_rolls_back_both_owners_indexes_and_events_on_second_audit_failure() {
    let storage = Database::new();
    let sink = storage.sink();
    let service = storage.teams(sink.clone());
    let actor = actor();
    let destination = OrganizationId::parse("org_dest0000").unwrap();
    let id = ProjectId::parse("prj_transfer0").unwrap();
    let store = OrganizationStore::new(storage.adapter.clone(), Durability::Sync).unwrap();
    let projects = ProjectStore::new(storage.adapter.clone(), Durability::Sync).unwrap();
    let api = ProjectEnvironmentService::new(projects.clone(), store.clone(), sink.clone());
    for team in [team(), destination.clone()] {
        block_on(service.create_organization(&actor, team, "Team", 1)).unwrap();
    }
    block_on(api.create_project(
        &actor,
        NewProject {
            id: id.clone(),
            organization_id: team(),
            name: "Project".into(),
            region: "us-east-1".into(),
            now_unix_seconds: 2,
        },
    ))
    .unwrap();
    let before = storage.rows();
    let count = storage.count(DETAIL);
    storage.abort_insert(
        DETAIL,
        &format!(
            "(SELECT count(*) FROM mako_kv WHERE instr(key, CAST('{DETAIL}' AS BLOB)) > 0) = {}",
            count + 1
        ),
    );
    assert!(matches!(
        block_on(api.commit_transfer(&actor, &id, &destination, 3)),
        Err(ProjectStoreError::Storage(StorageError {
            kind: StorageErrorKind::Unavailable,
            ..
        }))
    ));
    assert!(!sink.healthy());
    assert_eq!(before, storage.rows());
    storage
        .db
        .execute_batch("DROP TRIGGER reject_audit")
        .unwrap();
    let api = ProjectEnvironmentService::new(projects, store.clone(), storage.sink());
    block_on(api.commit_transfer(&actor, &id, &destination, 3)).unwrap();
    for domain in [DETAIL, GUARD, ACTIVITY] {
        assert_eq!(storage.count(domain), count + 2);
    }
    for team in [team(), destination] {
        assert_eq!(
            block_on(store.get_membership(&team, actor.identity_id()))
                .unwrap()
                .unwrap()
                .role(),
            mako_control_plane::OrganizationRole::Owner
        );
    }
}

fn control(action: ControlAuditAction) -> ControlAuditEvent {
    ControlAuditEvent {
        organization_id: team(),
        actor_id: actor().identity_id().clone(),
        action,
        target: "prj_audit000/env_audit000/target".to_owned(),
        outcome: ControlAuditOutcome::Allowed,
        at_unix_seconds: 10,
    }
}

fn assert_distinct_with_retries(count: i64, record: impl Fn(&PersistentControlAudit)) {
    let storage = Database::new();
    let sink = storage.sink();
    record(&sink);
    assert!(sink.healthy());
    for domain in [DETAIL, GUARD, ACTIVITY] {
        assert_eq!(storage.count(domain), count, "{domain}");
    }
    let rows = storage.rows();
    record(&sink);
    assert!(sink.healthy());
    assert_eq!(storage.rows(), rows);
}

#[test]
fn same_second_control_reads_distinguish_the_session_and_each_acting_token() {
    assert_distinct_with_retries(3, |sink| {
        let read = || ControlAuditSink::record(sink, control(ControlAuditAction::OrganizationRead));
        read();
        acting_as_token("atm_ci000001", read);
        acting_as_token("atm_ci000002", read);
    });
}

#[test]
fn same_second_control_denial_and_success_are_distinct() {
    for action in [
        ControlAuditAction::OrganizationDeleteRequest,
        ControlAuditAction::ApplicationUserDelete,
    ] {
        assert_distinct_with_retries(2, |sink| {
            let event = control(action);
            let mut denied = event.clone();
            denied.outcome = ControlAuditOutcome::Denied;
            ControlAuditSink::record(sink, denied);
            ControlAuditSink::record(sink, event);
        });
    }
}

#[test]
fn same_second_operator_denial_and_success_are_distinct() {
    use OperatorAuditOutcome::{Allowed, Denied};
    assert_distinct_with_retries(3, |sink| {
        for (outcome, reason) in [
            (Denied, "private reason"),
            (Allowed, "private reason"),
            (Allowed, "another private reason"),
        ] {
            OperatorAuditSink::record(
                sink,
                OperatorAuditEvent {
                    operator_id: OperatorId::parse("opr_audit000").unwrap(),
                    action: OperatorAuditAction::TenantRead,
                    project_id: ProjectId::parse("prj_audit000").unwrap(),
                    target: "tenant".into(),
                    reason: reason.into(),
                    outcome,
                    at_unix_seconds: 10,
                },
            );
        }
    });
}

#[test]
fn same_second_authentication_outcomes_are_distinct() {
    use OperatorAuthenticationAuditOutcome::{Allowed, Denied, Throttled};
    assert_distinct_with_retries(3, |sink| {
        for outcome in [Denied, Throttled, Allowed] {
            OperatorAuthenticationAuditSink::record(
                sink,
                OperatorAuthenticationAuditEvent {
                    operator_id: Some(OperatorId::parse("opr_audit000").unwrap()),
                    action: OperatorAuthenticationAuditAction::SignIn,
                    classification: "password",
                    outcome,
                    at_unix_seconds: 10,
                },
            );
        }
    });
}

#[test]
fn same_second_anonymous_authentication_is_distinct_from_a_named_operator() {
    assert_distinct_with_retries(2, |sink| {
        for operator_id in [None, Some(OperatorId::parse("opr_anonymousauth").unwrap())] {
            OperatorAuthenticationAuditSink::record(
                sink,
                OperatorAuthenticationAuditEvent {
                    operator_id,
                    action: OperatorAuthenticationAuditAction::SignIn,
                    classification: "password",
                    outcome: OperatorAuthenticationAuditOutcome::Denied,
                    at_unix_seconds: 10,
                },
            );
        }
    });
}

fn assert_action_atomic(
    action: &str,
    commit: impl Fn(&PersistentControlAudit, &SqliteAdapter) -> StorageResult<CompareAndWriteResult>,
) {
    let storage = Database::new();
    storage.abort_insert(
        DETAIL,
        "EXISTS(SELECT 1 FROM mako_kv WHERE key = CAST('business' AS BLOB))",
    );
    let sink = storage.sink();
    let result = commit(&sink, &storage.adapter);
    assert_eq!(
        result.unwrap_err().kind,
        StorageErrorKind::Unavailable,
        "{action}"
    );
    assert!(!sink.healthy(), "{action}");
    assert!(storage.rows().is_empty(), "{action}");

    // Rule out an invalid request or an audit encoding failure. Removing
    // only the trigger and restarting the sink must allow the same batch.
    storage
        .db
        .execute_batch("DROP TRIGGER reject_audit")
        .unwrap();
    let restarted = storage.sink();
    assert_eq!(
        commit(&restarted, &storage.adapter).unwrap(),
        CompareAndWriteResult::Applied,
        "{action}"
    );
    assert_eq!(storage.rows().len(), 5, "{action}");
    for domain in [DETAIL, GUARD, ACTIVITY] {
        assert_eq!(storage.count(domain), 1, "{action} {domain}");
    }
}

#[test]
fn every_local_audit_action_aborts_the_business_batch_on_sqlite_failure() {
    use ControlAuditAction as C;
    use OperatorAuditAction as O;
    use OperatorAuthenticationAuditAction as A;
    for action in [
        C::OrganizationCreate,
        C::OrganizationUpdate,
        C::OrganizationRestore,
        C::OrganizationDeleteRequest,
        C::InvitationCreate,
        C::InvitationAccept,
        C::MembershipUpdate,
        C::MembershipDelete,
        C::ProjectCreate,
        C::ProjectSuspend,
        C::ProjectRestore,
        C::ProjectDeleteRequest,
        C::ProjectRename,
        C::ProjectTransfer,
        C::EnvironmentCreate,
        C::EnvironmentSuspend,
        C::EnvironmentRestore,
        C::EnvironmentDeleteRequest,
        C::CollectionCreate,
        C::CollectionSchemaPublish,
        C::CollectionMigrationCreate,
        C::CollectionIndexCreate,
        C::CollectionIndexDelete,
        C::PolicyDraftCreate,
        C::PolicyValidate,
        C::PolicyActivate,
        C::PolicyRollback,
        C::ExplorerGrantIssue,
        C::ExplorerGrantRevoke,
        C::DataJobCreate,
        C::DataJobDryRun,
        C::DataJobConfirm,
        C::DataJobCancel,
        C::DataJobArtifactUpload,
        C::CredentialCreate,
        C::CredentialRotate,
        C::CredentialRetire,
        C::SigningKeyRotate,
        C::FunctionSecretCreate,
        C::FunctionSecretRotate,
        C::FunctionSecretRetire,
        C::EmailTemplateUpdate,
        C::FunctionCreate,
        C::FunctionConfigure,
        C::FunctionBundleUpload,
        C::FunctionDeploy,
        C::FunctionHealthCheck,
        C::FunctionPromote,
        C::FunctionRollback,
        C::FunctionDelete,
        C::WebhookEndpointCreate,
        C::WebhookEndpointUpdate,
        C::WebhookEndpointDelete,
        C::WebhookEndpointRotateSecret,
        C::WebhookEndpointResume,
        C::WebhookEndpointRedeliver,
        C::FunctionScheduleCreate,
        C::FunctionScheduleUpdate,
        C::FunctionScheduleDelete,
        C::FunctionScheduleRunNow,
        C::AllowedOriginsUpdate,
        C::CustomDomainCreate,
        C::CustomDomainDelete,
        C::CustomDomainVerify,
        C::AutomationTokenCreate,
        C::AutomationTokenRotate,
        C::AutomationTokenRevoke,
    ] {
        assert_action_atomic(action.as_str(), |sink, adapter| {
            block_on(ControlAuditSink::commit(
                sink,
                adapter,
                write(),
                &[control(action)],
            ))
        });
    }
    for action in [
        O::ProvisioningRepair,
        O::QuotaOverride,
        O::PlanChange,
        O::PlanException,
        O::CreditGrant,
        O::AbuseResponse,
        O::SupportSessionCreate,
        O::SupportSessionRevoke,
    ] {
        let event = OperatorAuditEvent {
            operator_id: OperatorId::parse("opr_audit000").unwrap(),
            action,
            project_id: ProjectId::parse("prj_audit000").unwrap(),
            target: "example".into(),
            reason: "private reason".into(),
            outcome: OperatorAuditOutcome::Allowed,
            at_unix_seconds: 10,
        };
        assert_action_atomic(action.as_str(), |sink, adapter| {
            block_on(OperatorAuditSink::commit(
                sink,
                adapter,
                write(),
                std::slice::from_ref(&event),
            ))
        });
    }
    for (action, classification) in [
        (A::SignIn, "password"),
        (A::SignOut, "password_session"),
        (A::PasswordStepUp, "password"),
        (A::SessionRevocation, "identity_security_event"),
        (A::EntitlementChange, "grant"),
        (A::EntitlementChange, "replace"),
        (A::EntitlementChange, "revoke"),
        (A::EntitlementChange, "initial_bootstrap"),
        (
            A::DeveloperRoleRepair,
            "combined_bootstrap_developer_admission_repair",
        ),
    ] {
        let event = OperatorAuthenticationAuditEvent {
            operator_id: Some(OperatorId::parse("opr_audit000").unwrap()),
            action,
            outcome: OperatorAuthenticationAuditOutcome::Allowed,
            classification,
            at_unix_seconds: 10,
        };
        assert_action_atomic(classification, |sink, adapter| {
            block_on(OperatorAuthenticationAuditSink::commit(
                sink,
                adapter,
                write(),
                std::slice::from_ref(&event),
            ))
        });
    }
}

#[test]
fn domain_conflicts_keep_their_index_and_idempotent_events_reuse_original_bytes() {
    let storage = Database::new();
    let sink = storage.sink();
    let original = control(ControlAuditAction::MembershipDelete);
    let commit = |request, event| {
        block_on(ControlAuditSink::commit(
            sink.as_ref(),
            storage.adapter.as_ref(),
            request,
            &[event],
        ))
    };
    assert_eq!(
        commit(write(), original.clone()).unwrap(),
        CompareAndWriteResult::Applied
    );
    let rows = storage.rows();
    let mut failed = write();
    failed.conditions.insert(
        0,
        KeyCondition::Present {
            key: b"secondary".to_vec(),
        },
    );
    assert_eq!(
        commit(failed, control(ControlAuditAction::MembershipUpdate)).unwrap(),
        CompareAndWriteResult::Conflict {
            failed_condition: 1,
            actual_value: Some(b"changed".to_vec())
        }
    );
    assert!(sink.healthy());
    assert_eq!(storage.rows(), rows);
    let mut retry = write();
    retry.conditions.clear();
    assert_eq!(
        commit(retry.clone(), original.clone()).unwrap(),
        CompareAndWriteResult::Applied
    );
    assert_eq!(storage.rows(), rows);
    // The token now gets its own ID. Seed that ID with different actor
    // details to exercise a real guard conflict through the same commit path.
    let token = "atm_example00";
    let mut collision =
        acting_as_token(token, || PersistentControlAudit::control(&original)).unwrap();
    collision.event.details = event_details(&original.target, None);
    assert!(sink.append(&collision.tenant, collision.category, collision.event));
    let rows = storage.rows();
    retry.batch.put(b"business", b"must not land");
    let result = acting_as_token(token, || commit(retry, original));
    assert_eq!(result.unwrap_err().kind, StorageErrorKind::Unavailable);
    assert!(!sink.healthy());
    assert_eq!(storage.rows(), rows);
}
