## Why

Overwriting a fixed set of documents keeps every former row and transaction log entry. A replica with lost data can also start empty under a marker that looks valid.

## What Changes

- Configure history retention, read lifetime and automatic checkpoint size for each Mako database.
- Report retryable expired reads and sessions while preserving unresolved transaction identities.
- **BREAKING** Reject earlier volume formats unchanged. Reserve creation for a fresh volume and require existing data and log on restart.
- **BREAKING** Replace offline replica copies with empty learners, replicated addresses, progress and guarded promotion.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `storage/embedded-raft` covers IPv4 endpoints, operator status and in-place growth.
- `storage/production-rocksdb` covers volume identity, cleanup limits and bounded growth.
- `storage/document-engine` covers expiration of reads and storage sessions.

## Impact

The data plane, edge gateway and telemetry query service share these Mako settings. Operators must select a compatible release and provision new volumes. SQLite and application change-feed retention are unchanged.
