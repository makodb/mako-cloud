use std::{
    sync::{
        Arc, Barrier, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures::executor::block_on;
use mako_identity::NormalizedEmail;
use mako_storage::{
    Durability, MemoryAdapter, SqliteAdapter, SqliteConfig, StorageResult, WriteBatch,
};

use super::*;
use crate::{
    ControlAuditAction, ControlAuditEvent, ControlAuditOutcome, ControlAuditSink,
    DeveloperLookupKey, DeveloperPrincipal, DeveloperRegistrationError, DeveloperRegistrationStore,
    InvitationId, NewInvitation, OrganizationService, OrganizationServiceError, OrganizationStore,
};

/// Hold the first two writers *after* both authorizations and witness reads.
/// A start barrier alone does not reliably reproduce the old race.
#[derive(Default)]
struct Rendezvous {
    waiting: Mutex<usize>,
    ready: Condvar,
    successes: AtomicUsize,
}

#[async_trait::async_trait]
impl ControlAuditSink for Rendezvous {
    fn record(&self, event: ControlAuditEvent) {
        if event.outcome == ControlAuditOutcome::Allowed
            && matches!(
                event.action,
                ControlAuditAction::MembershipUpdate | ControlAuditAction::MembershipDelete
            )
        {
            self.successes.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn commit(
        &self,
        adapter: &dyn KvAdapter,
        write: AtomicWrite,
        events: &[ControlAuditEvent],
    ) -> StorageResult<CompareAndWriteResult> {
        if matches!(
            events[0].action,
            ControlAuditAction::MembershipUpdate | ControlAuditAction::MembershipDelete
        ) {
            let mut count = self.waiting.lock().unwrap();
            *count += 1;
            self.ready.notify_all();
            let (count, _) = self
                .ready
                .wait_timeout_while(count, Duration::from_secs(30), |n| *n < 2)
                .unwrap();
            assert!(*count >= 2, "both operations must get past the owner read");
        }
        crate::audited::observe(adapter, write, events, |event| self.record(event)).await
    }
}

async fn account(store: &DeveloperRegistrationStore, name: &str) -> DeveloperPrincipal {
    let id = DeveloperIdentityId::parse(format!("dev_owner{name}")).unwrap();
    let email = format!("{name}@example.test");
    let identity = AuthenticationIdentityRecord::new_verified(
        id.clone(),
        NormalizedEmail::parse(&email).unwrap(),
        name,
        "$argon2id$test-only-placeholder-password-hash",
        1,
    )
    .unwrap();
    let role = DeveloperRoleRecord::new_active_for_local_bootstrap(id.clone(), 1).unwrap();
    store
        .create_authentication_identity(&identity)
        .await
        .unwrap();
    store.create_developer_role(&identity, &role).await.unwrap();
    DeveloperPrincipal::for_local_bootstrap(id, &email)
}

async fn add_owner(
    service: &OrganizationService,
    team: &OrganizationId,
    owner: &DeveloperPrincipal,
    added: &DeveloperPrincipal,
    number: usize,
) {
    let issued = service
        .invite(
            owner,
            NewInvitation {
                id: InvitationId::parse(format!("inv_owner{number:06}")).unwrap(),
                organization_id: team.clone(),
                normalized_email: added.normalized_email().to_owned(),
                role: OrganizationRole::Owner,
                created_at_unix_seconds: 11,
                expires_at_unix_seconds: 100,
            },
        )
        .await
        .unwrap();
    service
        .accept_invitation(added, issued.invitation.id(), &issued.token, 12)
        .await
        .unwrap();
}

fn race(adapter: Arc<dyn KvAdapter>, durability: Durability) {
    let store = OrganizationStore::new(adapter.clone(), durability).unwrap();
    let accounts = DeveloperRegistrationStore::new(
        adapter.clone(),
        durability,
        DeveloperLookupKey::derive(b"ownership tests"),
    )
    .unwrap();
    let first = block_on(account(&accounts, "first"));
    let second = block_on(account(&accounts, "second"));

    for number in 0..48 {
        let audit = Arc::new(Rendezvous::default());
        let service = OrganizationService::new(store.clone(), audit.clone());
        let team = OrganizationId::parse(format!("org_race{number:06}")).unwrap();
        block_on(service.create_organization(&first, team.clone(), "Two owners", 10)).unwrap();
        block_on(add_owner(&service, &team, &first, &second, number));
        let (cross, remove_first, remove_second) = match number % 6 {
            0 | 1 => (true, false, false), // demote each other
            2 => (false, false, false),    // both resign
            3 => (true, true, true),       // remove each other
            4 => (false, true, true),      // both leave
            _ => (false, true, false),     // leave vs resign
        };
        let change = |actor: &DeveloperPrincipal, other: &DeveloperPrincipal, remove| {
            let target = if cross { other } else { actor }.identity_id();
            if remove {
                block_on(service.remove_membership(actor, &team, target, 13))
            } else {
                block_on(service.change_membership_role(
                    actor,
                    &team,
                    target,
                    OrganizationRole::Viewer,
                    13,
                ))
                .map(drop)
            }
        };
        let outcomes = std::thread::scope(|scope| {
            let a = scope.spawn(|| change(&first, &second, remove_first));
            let b = scope.spawn(|| change(&second, &first, remove_second));
            [a.join().unwrap(), b.join().unwrap()]
        });
        assert_eq!(
            outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
            1,
            "{outcomes:?}"
        );
        let refusal = outcomes.into_iter().find_map(Result::err).unwrap();
        assert!(matches!(
            (cross, refusal),
            (false, OrganizationServiceError::LastOwner)
                | (true, OrganizationServiceError::Forbidden)
        ));
        assert_eq!(audit.successes.load(Ordering::SeqCst), 1);
        let members =
            block_on(store.list_memberships(&team, NonZeroUsize::new(3).unwrap())).unwrap();
        assert_eq!(
            members
                .iter()
                .filter(|m| m.role() == OrganizationRole::Owner)
                .count(),
            1
        );
        for owner in [&first, &second] {
            let key =
                ControlKeyspace::developer_organization_key(owner.identity_id(), &team).unwrap();
            assert_eq!(
                block_on(adapter.get(&key)).unwrap().is_some(),
                members
                    .iter()
                    .any(|m| m.developer_identity_id() == owner.identity_id())
            );
        }
    }
    race_account_loss(&store, &accounts);
}

fn race_account_loss(store: &OrganizationStore, accounts: &DeveloperRegistrationStore) {
    for number in 0..16 {
        let audit = Arc::new(Rendezvous::default());
        let service = OrganizationService::new(store.clone(), audit.clone());
        let a = block_on(account(accounts, &format!("left{number:04}")));
        let b = block_on(account(accounts, &format!("right{number:04}")));
        let team = OrganizationId::parse(format!("org_loss{number:06}")).unwrap();
        block_on(service.create_organization(&a, team.clone(), "Owners", 10)).unwrap();
        block_on(add_owner(&service, &team, &a, &b, 100 + number));
        let transition = |owner: &DeveloperPrincipal, status, now| {
            let before = block_on(accounts.get_account(owner.identity_id()))
                .unwrap()
                .unwrap();
            let mut after = before.clone();
            after.transition(status, now).unwrap();
            block_on(accounts.replace_account(&before, &after)).unwrap();
            assert_eq!(
                block_on(accounts.get_account(owner.identity_id()))
                    .unwrap()
                    .unwrap(),
                after
            );
        };

        if number % 2 == 0 {
            // Both account actions must succeed, even if they temporarily
            // leave no usable session. Neither may remove a membership.
            let start = Barrier::new(2);
            std::thread::scope(|scope| {
                let deleted = scope.spawn(|| {
                    start.wait();
                    transition(&a, DeveloperIdentityStatus::Deleted, 13);
                });
                start.wait();
                transition(&b, DeveloperIdentityStatus::Disabled, 13);
                deleted.join().unwrap();
            });
            transition(&b, DeveloperIdentityStatus::Active, 14);
        } else {
            // Hold the leave after it has observed A as a usable owner.
            // A's deletion must win, invalidate that read and stop the leave.
            std::thread::scope(|scope| {
                let leaving = scope
                    .spawn(|| block_on(service.remove_membership(&b, &team, b.identity_id(), 13)));
                let (mut count, _) = audit
                    .ready
                    .wait_timeout_while(
                        audit.waiting.lock().unwrap(),
                        Duration::from_secs(30),
                        |n| *n == 0,
                    )
                    .unwrap();
                assert_eq!(*count, 1);
                transition(&a, DeveloperIdentityStatus::Deleted, 13);
                *count += 1;
                audit.ready.notify_all();
                drop(count);
                assert!(matches!(
                    leaving.join().unwrap(),
                    Err(OrganizationServiceError::LastOwner)
                ));
            });
            assert_eq!(audit.successes.load(Ordering::SeqCst), 0);
        }
        let members =
            block_on(store.list_memberships(&team, NonZeroUsize::new(3).unwrap())).unwrap();
        assert_eq!(members.len(), 2);
        assert!(members.iter().all(|m| m.role() == OrganizationRole::Owner));
        let active = [&a, &b].into_iter().filter(|owner| {
            let member = block_on(store.get_membership(&team, owner.identity_id())).unwrap();
            let account = block_on(accounts.get_account(owner.identity_id()))
                .unwrap()
                .unwrap();
            member.is_some_and(|m| m.role() == OrganizationRole::Owner)
                && account.status() == DeveloperIdentityStatus::Active
                && account.authentication_security_status() == AuthenticationSecurityStatus::Active
        });
        assert_eq!(active.count(), 1);
    }
}

#[test]
fn concurrent_demotions_removals_and_leaves_keep_one_owner_in_memory() {
    race(Arc::new(MemoryAdapter::new()), Durability::Memory);
}

#[test]
fn concurrent_demotions_removals_and_leaves_keep_one_owner_in_sqlite() {
    let directory = tempfile::tempdir().unwrap();
    let mut config = SqliteConfig::new(directory.path().join("owners.sqlite3"), "ownership-tests");
    config.create_if_missing = true;
    config.disk_warning_free_bytes = 2;
    config.disk_critical_free_bytes = 1;
    race(
        Arc::new(SqliteAdapter::open(config).unwrap()),
        Durability::Sync,
    );
}

#[test]
fn only_active_verified_coowners_count_even_with_one_member_per_page() {
    block_on(async {
        // A missing or inactive co-owner on page one must not hide a later active one.
        let adapter: Arc<dyn KvAdapter> = Arc::new(MemoryAdapter::with_limits(
            NonZeroUsize::new(64).unwrap(),
            NonZeroUsize::new(1).unwrap(),
        ));
        let accounts = DeveloperRegistrationStore::new(
            adapter.clone(),
            Durability::Memory,
            DeveloperLookupKey::derive(b"ownership tests"),
        )
        .unwrap();
        let first = account(&accounts, "first").await;
        let second = account(&accounts, "second").await;
        let store = OrganizationStore::new(adapter, Durability::Memory).unwrap();
        let service = OrganizationService::new(store.clone(), Arc::new(Rendezvous::default()));
        let a = OrganizationId::parse("org_shared00").unwrap();
        let b = OrganizationId::parse("org_sole0000").unwrap();
        for team in [&a, &b] {
            service
                .create_organization(&first, team.clone(), "Team", 10)
                .await
                .unwrap();
        }
        add_owner(&service, &a, &first, &second, 1).await;
        let previous = accounts
            .get_account(first.identity_id())
            .await
            .unwrap()
            .unwrap();
        let sole = store
            .get_membership(&b, first.identity_id())
            .await
            .unwrap()
            .unwrap();
        let mut demoted = sole.clone();
        demoted.change_role(OrganizationRole::Viewer, 14);
        assert!(matches!(
            store.replace_membership(&sole, &demoted).await,
            Err(Error::LastOwner)
        ));
        assert!(matches!(
            store.delete_membership(&sole).await,
            Err(Error::LastOwner)
        ));
        let mut unverified = serde_json::to_value(previous.identity()).unwrap();
        unverified["emailVerifiedAtUnixSeconds"] = serde_json::Value::Null;
        let unverified = serde_json::from_value(unverified).unwrap();
        accounts
            .replace_authentication_identity(previous.identity(), &unverified)
            .await
            .unwrap();
        assert!(matches!(
            service
                .remove_membership(&second, &a, second.identity_id(), 15)
                .await,
            Err(OrganizationServiceError::LastOwner)
        ));
        accounts
            .replace_authentication_identity(&unverified, previous.identity())
            .await
            .unwrap();

        let mut disabled = previous.clone();
        disabled
            .transition(DeveloperIdentityStatus::Disabled, 16)
            .unwrap();
        accounts
            .replace_account(&previous, &disabled)
            .await
            .unwrap();
        assert_eq!(
            store.get_membership(&b, first.identity_id()).await.unwrap(),
            Some(sole)
        );
        assert!(matches!(
            service
                .remove_membership(&second, &a, second.identity_id(), 17)
                .await,
            Err(OrganizationServiceError::LastOwner)
        ));
        let third = account(&accounts, "third").await;
        add_owner(&service, &a, &second, &third, 2).await;
        let leaving = store
            .get_membership(&a, second.identity_id())
            .await
            .unwrap()
            .unwrap();
        store
            .delete_membership(&leaving)
            .await
            .expect("find the third owner on the last page");
        let remaining = store
            .get_membership(&a, third.identity_id())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            store.delete_membership(&remaining).await,
            Err(Error::LastOwner)
        ));
    });
}

#[test]
fn two_resignations_reread_a_stale_witness_when_a_third_owner_remains() {
    let adapter: Arc<dyn KvAdapter> = Arc::new(MemoryAdapter::new());
    let store = OrganizationStore::new(adapter, Durability::Memory).unwrap();
    let audit = Arc::new(Rendezvous::default());
    let service = OrganizationService::new(store.clone(), audit.clone());
    let developer = |name: &str| {
        DeveloperPrincipal::for_local_bootstrap(
            DeveloperIdentityId::parse(format!("dev_{name}")).unwrap(),
            &format!("{name}@example.test"),
        )
    };
    let first = developer("aaaaaaaa");
    let second = developer("bbbbbbbb");
    let third = developer("cccccccc");
    let team = team_id();
    block_on(service.create_organization(&first, team.clone(), "Three owners", 10)).unwrap();
    block_on(add_owner(&service, &team, &first, &second, 1));
    block_on(add_owner(&service, &team, &first, &third, 2));
    let resign = |actor: &DeveloperPrincipal| {
        block_on(service.change_membership_role(
            actor,
            &team,
            actor.identity_id(),
            OrganizationRole::Viewer,
            14,
        ))
        .unwrap();
    };
    std::thread::scope(|scope| {
        let a = scope.spawn(|| resign(&first));
        let b = scope.spawn(|| resign(&second));
        a.join().unwrap();
        b.join().unwrap();
    });
    assert_eq!(
        *audit.waiting.lock().unwrap(),
        3,
        "one of the initial witnesses must have changed"
    );
    assert_eq!(audit.successes.load(Ordering::SeqCst), 2);
    assert!(matches!(
        block_on(service.remove_membership(&third, &team, third.identity_id(), 15)),
        Err(OrganizationServiceError::LastOwner)
    ));
}

fn team_id() -> OrganizationId {
    OrganizationId::parse("org_racetest").unwrap()
}

#[test]
fn suspending_an_owner_invalidates_a_pending_membership_removal() {
    block_on(async {
        let adapter: Arc<dyn KvAdapter> = Arc::new(MemoryAdapter::new());
        let accounts = DeveloperRegistrationStore::new(
            adapter.clone(),
            Durability::Memory,
            DeveloperLookupKey::derive(b"ownership tests"),
        )
        .unwrap();
        let first = account(&accounts, "first").await;
        let second = account(&accounts, "second").await;
        let store = OrganizationStore::new(adapter.clone(), Durability::Memory).unwrap();
        let service = OrganizationService::new(store.clone(), Arc::new(Rendezvous::default()));
        let team = team_id();
        let id = first.identity_id();
        let previous = accounts
            .get_authentication_identity(id)
            .await
            .unwrap()
            .unwrap();
        let mut suspended = previous.clone();
        suspended
            .transition_security(AuthenticationSecurityStatus::Suspended, 14)
            .unwrap();
        service
            .create_organization(&first, team.clone(), "New team", 10)
            .await
            .unwrap();
        add_owner(&service, &team, &first, &second, 1).await;
        let target = second.identity_id();
        let mut conditions = Vec::new();
        retain_another(adapter.as_ref(), &team, target, &mut conditions)
            .await
            .unwrap();
        accounts
            .replace_authentication_identity(&previous, &suspended)
            .await
            .unwrap();
        let mut batch = WriteBatch::new();
        batch.delete(ControlKeyspace::membership_key(&team, target).unwrap());
        assert!(matches!(
            adapter
                .compare_and_write(AtomicWrite {
                    conditions,
                    batch,
                    durability: Durability::Memory
                })
                .await
                .unwrap(),
            CompareAndWriteResult::Conflict { .. }
        ));
        let membership = store.get_membership(&team, target).await.unwrap().unwrap();
        assert!(matches!(
            store.delete_membership(&membership).await,
            Err(Error::LastOwner)
        ));
    });
}

#[test]
fn membership_conflicts_are_bounded_and_never_report_an_uncommitted_change() {
    struct Conflicts(AtomicUsize);
    #[async_trait::async_trait]
    impl ControlAuditSink for Conflicts {
        fn record(&self, _: ControlAuditEvent) {
            panic!("must not record an uncommitted change");
        }

        async fn commit(
            &self,
            _: &dyn KvAdapter,
            _: AtomicWrite,
            _: &[ControlAuditEvent],
        ) -> StorageResult<CompareAndWriteResult> {
            assert!(self.0.fetch_add(1, Ordering::SeqCst) < ATTEMPTS);
            Ok(CompareAndWriteResult::Conflict {
                failed_condition: 0,
                actual_value: None,
            })
        }
    }
    let store = OrganizationStore::new(Arc::new(MemoryAdapter::new()), Durability::Memory).unwrap();
    let first = DeveloperPrincipal::for_local_bootstrap(
        DeveloperIdentityId::parse("dev_first000").unwrap(),
        "first@example.test",
    );
    let second = DeveloperPrincipal::for_local_bootstrap(
        DeveloperIdentityId::parse("dev_second00").unwrap(),
        "second@example.test",
    );
    let setup = OrganizationService::new(store.clone(), Arc::new(Rendezvous::default()));
    let team = team_id();
    block_on(setup.create_organization(&first, team.clone(), "Owners", 10)).unwrap();
    block_on(add_owner(&setup, &team, &first, &second, 1));
    let conflicts = Arc::new(Conflicts(AtomicUsize::new(0)));
    let service = OrganizationService::new(store.clone(), conflicts.clone());
    assert!(matches!(
        block_on(service.remove_membership(&first, &team, second.identity_id(), 15)),
        Err(OrganizationServiceError::Store(Error::Conflict))
    ));
    assert_eq!(conflicts.0.load(Ordering::SeqCst), ATTEMPTS);
    assert_eq!(
        block_on(store.get_membership(&team, second.identity_id()))
            .unwrap()
            .unwrap()
            .role(),
        OrganizationRole::Owner
    );
}

#[test]
fn personal_space_allows_identity_deletion_and_stale_tokens_still_conflict() {
    use crate::{DeveloperAuthTokenId, DeveloperAuthTokenPurpose, DeveloperAuthTokenRecord};

    for account_and_role in [true, false] {
        block_on(async {
            let adapter: Arc<dyn KvAdapter> = Arc::new(MemoryAdapter::new());
            let accounts = DeveloperRegistrationStore::new(
                adapter.clone(),
                Durability::Memory,
                DeveloperLookupKey::derive(b"ownership tests"),
            )
            .unwrap();
            accounts.migrate_legacy_developers().await.unwrap();
            let owner = account(&accounts, "person").await;
            let store = OrganizationStore::new(adapter.clone(), Durability::Memory).unwrap();
            let service = OrganizationService::new(store.clone(), Arc::new(Rendezvous::default()));
            service
                .ensure_personal_organization(&owner, team_id(), 10)
                .await
                .unwrap();
            let id = owner.identity_id();
            let previous = accounts.get_account(id).await.unwrap().unwrap();
            let mut next = previous.clone();
            next.transition(DeveloperIdentityStatus::Deleted, 14)
                .unwrap();
            let purpose = DeveloperAuthTokenPurpose::PasswordRecovery;
            let token = DeveloperAuthTokenRecord::new(
                DeveloperAuthTokenId::parse("dat_test0000").unwrap(),
                id.clone(),
                purpose,
                "a".repeat(64),
                10,
                100,
            )
            .unwrap();
            let mut consumed = token.clone();
            consumed.consume(14).unwrap();
            let mut seed = WriteBatch::new();
            seed.put(
                ControlKeyspace::developer_token_key(token.digest()).unwrap(),
                serde_json::to_vec(&token).unwrap(),
            );
            seed.put(
                ControlKeyspace::developer_identity_token_key(id, purpose).unwrap(),
                serde_json::to_vec(token.digest()).unwrap(),
            );
            adapter.write(seed, Durability::Memory).await.unwrap();
            // A genuinely stale token still prevents the whole change.
            assert!(matches!(
                accounts
                    .consume_token_and_replace_account(&previous, &next, &consumed, &consumed)
                    .await,
                Err(DeveloperRegistrationError::Conflict)
            ));
            assert!(matches!(
                accounts
                    .consume_token_and_replace_authentication_identity(
                        previous.identity(),
                        next.identity(),
                        &consumed,
                        &consumed,
                    )
                    .await,
                Err(DeveloperRegistrationError::Conflict)
            ));
            assert_eq!(
                accounts.get_current_token(id, purpose).await.unwrap(),
                Some(token.clone())
            );
            assert_eq!(
                accounts.get_account(id).await.unwrap(),
                Some(previous.clone())
            );

            if account_and_role {
                accounts
                    .consume_token_and_replace_account(&previous, &next, &token, &consumed)
                    .await
                    .unwrap();
                assert_eq!(accounts.get_account(id).await.unwrap(), Some(next.clone()));
            } else {
                accounts
                    .consume_token_and_replace_authentication_identity(
                        previous.identity(),
                        next.identity(),
                        &token,
                        &consumed,
                    )
                    .await
                    .unwrap();
            }
            assert_eq!(accounts.get_current_token(id, purpose).await.unwrap(), None);
            assert_eq!(
                accounts
                    .get_authentication_identity(id)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(next.identity())
            );
            assert_eq!(
                store
                    .get_membership(&team_id(), id)
                    .await
                    .unwrap()
                    .unwrap()
                    .role(),
                OrganizationRole::Owner
            );
        });
    }
}
