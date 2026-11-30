## MODIFIED Requirements

### Requirement: Identity state is persistent, private, and recoverable
Developer identity, normalized-email uniqueness, credential, verification, recovery, session, lifecycle, idempotency, review, audit, and outbox state SHALL be stored transactionally in the control-plane-owned SQLite production authority and survive service and guest restart independently of tenant RocksDB. Intact-volume recovery and the offline RocksDB-to-SQLite migration MUST preserve this state without exposing secret material. Physical backup/restore is retired. Existing developer identities present before storage migration MUST retain their identifier, verification state, lifecycle, password hash, authorization epoch, sessions, wait-list history, and current access.

#### Scenario: Control plane restarts with pending applicants
- **WHEN** the service or VM restarts with its persistent SQLite storage intact
- **THEN** wait-list status, decisions, revocations, queued notices, and idempotency results recover without creating active, duplicate, or empty identities

#### Scenario: Existing deployment is migrated
- **WHEN** the verified storage migration processes a deployment containing existing developer identities
- **THEN** every identity and related credential, session, lifecycle, decision, audit, and outbox record retains its prior behavior and deterministic inventory in SQLite

#### Scenario: Tenant RocksDB is unavailable
- **WHEN** a developer registers, verifies, signs in, recovers a password, or inspects wait-list status while tenant RocksDB is unavailable
- **THEN** the control-owned identity lifecycle continues through SQLite without granting tenant data access or writing identity state to the failed database

### Requirement: Registration exposure is observable and deny-by-default
The reverse proxy SHALL expose only the documented public developer-auth and
wait-list self-service routes plus the already protected operator routes. It
MUST NOT expose private identity operations, raw storage, mail, metrics, or
session-issuance utilities. Registration, verification, authentication,
recovery, review, decision, mail-outbox, and denial signals SHALL be observable
with bounded cardinality and no raw email, password, token, reviewer note, IP
address, or session value in metric labels or ordinary logs. An operator MAY
explicitly accept the documented residual risks and select unrestricted
public-preview admission for one exact plan and blocker set without a calendar
expiry. That acceptance MUST remain revocable through an explicit manual pause
and MUST fail closed to source-restricted admission when its approval binding
or any non-waivable safeguard becomes invalid. Deploying a different release
MUST NOT by itself close admission; the approval records the release its
safeguards were measured on as provenance rather than as a binding.

Physical backup scheduling, export, restore, and backup-freshness admission checks
are retired for both RocksDB and SQLite. Readiness, TLS, integrity, route isolation
and emergency-stop safeguards MUST remain enforced.

#### Scenario: Public caller probes a private identity route
- **WHEN** an internet client requests an identity route outside the published allowlist
- **THEN** the proxy and service fail closed without invoking a private operation or revealing whether an identity exists

#### Scenario: Operator monitors wait-list health
- **WHEN** an authorized operator inspects registration health
- **THEN** the system reports aggregate rate, queue, decision, delivery, throttle, and failure signals without applicant identifiers or secrets in metrics

#### Scenario: Accepted preview remains open over time
- **WHEN** an operator has accepted the residual risks for the current plan and blocker set and every non-waivable safeguard remains valid
- **THEN** public-preview admission remains active without requiring periodic calendar-based renewal, and remains active across a release deployment

#### Scenario: Operator manually pauses public preview
- **WHEN** an authorized operator invokes the documented manual pause operation
- **THEN** public-preview admission atomically returns to source-restricted `pre_gate` without stopping private services or deleting wait-list state

#### Scenario: Persistent preview safety binding drifts
- **WHEN** the approval binding, TLS, readiness, intact-volume recovery evidence, route-isolation, integrity, or emergency-stop safeguard becomes invalid
- **THEN** the guard returns admission to `pre_gate` even though the operator has not manually paused it
