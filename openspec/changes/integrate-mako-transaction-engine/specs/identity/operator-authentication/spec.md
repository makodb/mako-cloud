## MODIFIED Requirements

### Requirement: Operator authentication survives qualified restart and recovery
Operator entitlements, authorization epochs, revocations, password-verification state, and protected session records SHALL use the control plane's SQLite ownership and migration controls. Restart, exact-release upgrade and SQLite-compatible rollback on the intact volume MUST preserve committed entitlements and MUST NOT resurrect expired or revoked sessions. Physical backup/restore is retired. Operator authentication and step-up MUST NOT require tenant data-plane RocksDB readiness.

#### Scenario: Restart preserves current authority
- **WHEN** the control plane restarts after committing an operator entitlement and a current session
- **THEN** the entitlement remains authoritative and the session is accepted only if it is still unexpired, unrevoked, credential-current, and operator-epoch-current

#### Scenario: Restore does not resurrect revoked access
- **WHEN** an operator attempts the retired SQLite physical restore command
- **THEN** the command is rejected without modifying the current authority or revocation state

#### Scenario: Operator signs in while tenant storage is down
- **WHEN** the control database is healthy and one or more tenant RocksDB services are unavailable
- **THEN** an eligible operator can establish and step up a cookie-backed operator session without bypassing normal password, entitlement, throttling, or audit controls

