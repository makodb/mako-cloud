## Why

Waiting for disk on each local document, receipt and counter update dominates the cost of a small push. Mako can now acknowledge a complete transaction once its journal bytes reach the operating system and recover a consistent prefix after a power failure.

## What Changes

- **BREAKING** A single server may lose recently acknowledged data, including document changes, sessions, usage and logs, on power loss or a kernel crash. There is no fixed loss window. Killing only the process preserves acknowledgements.
- Force the decisions that other durable systems or security checks rely on. Keep full SQLite sync and replicated writes unchanged.
- Reserve document positions before use and close abandoned gaps at startup. Existing checkpoints, live cursors and webhook feeds continue past a lost tail. Report a missing assumed master in the form RxDB already accepts.
- Test journal cuts and process death separately. Keep existing release thresholds and historical evidence.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `storage/production-rocksdb` defines local acknowledgement, forced boundaries, recovery and qualification.
- `storage/document-engine` covers atomic document writes and non-reusable positions.
- `sync/rxdb-replication` covers saved checkpoints, retry scope and missing masters.
- `sync/database-webhooks` distinguishes surviving changes from queued deliveries.
- `billing/metering` describes the loss boundary for telemetry batches.
- `operations/public-beta-environment` specifies what the original volume can recover.

## Impact

The data plane, edge gateway and telemetry store require a Mako revision with local WAL and explicit synchronous barriers. No configuration option, API change, new key encoding, migration or client upgrade is required. Operators must distinguish process death from loss of the machine's volatile state.
