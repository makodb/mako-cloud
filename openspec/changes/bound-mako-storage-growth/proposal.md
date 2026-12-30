## Why

Overwriting a fixed set of documents keeps every former row and transaction log entry. A replica with lost data can also start empty under a marker that looks valid.

## What Changes

- Configure history retention, read lifetime and automatic checkpoint size for each Mako database.
- Let callers repeat interrupted point reads without retaining a transaction result. Preserve unresolved write identities across transient resolution failures and session expiry.
- Distinguish a refused membership change from one that may have committed. Show the learner's gap when promotion must wait.
- **BREAKING** Reject earlier volume formats unchanged. Reserve creation for a fresh volume and require existing data and log on restart.
- **BREAKING** Replace offline replica copies with empty learners, replicated addresses, progress and guarded promotion.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `storage/embedded-raft` covers IPv4 endpoints, operator status, membership outcomes and recovery after growth or removal.
- `storage/production-rocksdb` covers volume identity, recovery, cleanup limits and bounded growth.
- `storage/document-engine` covers interrupted reads, expired views and storage sessions, and uncertain writes.

## Impact

The data plane, edge gateway and telemetry query service share these Mako settings. Operators must select a compatible release and provision new volumes. SQLite and application change-feed retention are unchanged.
