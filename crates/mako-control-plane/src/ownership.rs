//! Demotion or removal must leave another active owner at the commit point.
//! This check belongs to membership loss only. An operator must always be
//! able to suspend a compromised account without changing its memberships.
use std::num::NonZeroUsize;

use mako_storage::{
    AtomicWrite, CompareAndWriteResult, KeyCondition, KeyRange, KeyValue, KvAdapter, ScanDirection,
    ScanRequest,
};

use crate::{
    AuthenticationIdentityRecord, AuthenticationSecurityStatus, ControlKeyspace, DeveloperAccount,
    DeveloperIdentityId, DeveloperIdentityStatus, DeveloperRoleRecord, MembershipRecord,
    OrganizationId, OrganizationRole, OrganizationStoreError as Error,
};

pub(crate) const ATTEMPTS: usize = 3;

// A small adapter page is not evidence that there is no other owner.
async fn page(
    adapter: &dyn KvAdapter,
    range: &mut Option<KeyRange>,
) -> Result<Vec<KeyValue>, Error> {
    let Some(current) = range.take() else {
        return Ok(Vec::new());
    };
    let limit = adapter
        .capabilities()
        .maximum_scan_items
        .min(NonZeroUsize::new(256).unwrap());
    let entries = adapter
        .scan(ScanRequest::new(
            current.clone(),
            ScanDirection::Forward,
            limit,
        ))
        .await?;
    if entries.len() == limit.get() {
        *range =
            ControlKeyspace::range_after(current, entries.last().map(|entry| entry.key.clone()));
    }
    Ok(entries)
}

fn observed(key: Vec<u8>, value: Option<Vec<u8>>) -> KeyCondition {
    match value {
        Some(value) => KeyCondition::ValueEquals { key, value },
        None => KeyCondition::Missing { key },
    }
}

/// Standalone identity providers can use memberships without a local account.
/// Once hosted registration has migrated, missing accounts cannot be witnesses.
async fn eligible(
    adapter: &dyn KvAdapter,
    developer: &DeveloperIdentityId,
) -> Result<Option<Vec<KeyCondition>>, Error> {
    let identity_key = ControlKeyspace::authentication_identity_key(developer)?;
    let role_key = ControlKeyspace::developer_role_key(developer)?;
    // A deleted role requires a deleted identity. Read the role first so
    // simultaneous deletion cannot pair that role with the old identity.
    let role = adapter.get(&role_key).await?;
    let identity = adapter.get(&identity_key).await?;
    let mut conditions = Vec::new();
    let account = match (&identity, &role) {
        (Some(identity), Some(role)) => {
            let identity: AuthenticationIdentityRecord = serde_json::from_slice(identity)?;
            // Verification can be withdrawn independently of the developer
            // role. Such an identity cannot serve as the remaining owner.
            if identity.email_verified_at_unix_seconds().is_none() {
                return Ok(None);
            }
            Some(
                DeveloperAccount::from_parts(
                    identity,
                    serde_json::from_slice::<DeveloperRoleRecord>(role)?,
                )
                .map_err(|_| Error::CorruptRecord)?,
            )
        }
        (None, None) => {
            let key = ControlKeyspace::developer_key(developer)?;
            let legacy = adapter.get(&key).await?;
            let account = legacy
                .as_deref()
                .map(crate::developer_registration::parse_legacy_account)
                .transpose()
                .map_err(|_| Error::CorruptRecord)?;
            conditions.push(observed(key, legacy));
            if account.is_none() {
                let marker = ControlKeyspace::developer_migration_key(
                    crate::developer_registration::DEVELOPER_MIGRATION_VERSION,
                )?;
                if adapter.get(&marker).await?.is_some() {
                    return Ok(None);
                }
                conditions.push(KeyCondition::Missing { key: marker });
            }
            account
        }
        _ => return Ok(None),
    };
    if let Some(account) = account {
        if account.id() != developer {
            return Err(Error::CorruptRecord);
        }
        if account.status() != DeveloperIdentityStatus::Active
            || account.authentication_security_status() != AuthenticationSecurityStatus::Active
            || account.email_verified_at_unix_seconds().is_none()
        {
            return Ok(None);
        }
    }
    conditions.push(observed(identity_key, identity));
    conditions.push(observed(role_key, role));
    Ok(Some(conditions))
}

async fn retain_another(
    adapter: &dyn KvAdapter,
    organization: &OrganizationId,
    departing: &DeveloperIdentityId,
    conditions: &mut Vec<KeyCondition>,
) -> Result<(), Error> {
    let mut range = Some(ControlKeyspace::memberships_range(organization)?);
    while range.is_some() {
        let entries = page(adapter, &mut range).await?;
        for entry in entries {
            let member: MembershipRecord = serde_json::from_slice(&entry.value)?;
            let developer = member.developer_identity_id();
            if member.organization_id() != organization
                || entry.key != ControlKeyspace::membership_key(organization, developer)?
            {
                return Err(Error::CorruptRecord);
            }
            if developer != departing
                && member.role() == OrganizationRole::Owner
                && let Some(active) = eligible(adapter, developer).await?
            {
                conditions.push(KeyCondition::ValueEquals {
                    key: entry.key,
                    value: entry.value,
                });
                conditions.extend(active);
                return Ok(());
            }
        }
    }
    Err(Error::LastOwner)
}

/// The service reauthorizes the actor on every conflict. Direct store
/// callers can retry a changed co-owner but must preserve the target CAS.
pub(crate) async fn commit_loss(
    adapter: &dyn KvAdapter,
    previous: &MembershipRecord,
    write: AtomicWrite,
    reauthorize: bool,
) -> Result<(), Error> {
    let attempts = if reauthorize { 1 } else { ATTEMPTS };
    for _ in 0..attempts {
        let mut guarded = write.clone();
        retain_another(
            adapter,
            previous.organization_id(),
            previous.developer_identity_id(),
            &mut guarded.conditions,
        )
        .await?;
        match adapter.compare_and_write(guarded).await? {
            CompareAndWriteResult::Applied => return Ok(()),
            CompareAndWriteResult::Conflict {
                failed_condition, ..
            } if failed_condition >= write.conditions.len() => continue,
            CompareAndWriteResult::Conflict { .. } => break,
        }
    }
    Err(Error::Conflict)
}

#[cfg(test)]
mod tests;
