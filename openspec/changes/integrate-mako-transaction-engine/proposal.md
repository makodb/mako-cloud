## Why

Cloud must run its RocksDB-backed services on Mako's distributed transaction
engine. Physical RocksDB and SQLite backup export is being retired rather than added to
Mako's public API.

## What Changes

- Replace the production RocksDB transaction adapter dependency with Mako's Rust facade.
- Use certified OCC+2PC compare-and-write, explicit uncertain-outcome handling,
  relaxed HLC read views and paged scans.
- Align supported batch limits, readiness and error reporting with the engine.
- **BREAKING**: remove RocksDB and SQLite backup/restore creation, exports and CLI commands.
- Update conformance, crash recovery and application integration tests, specs,
  operator documentation and release checks.

## Capabilities

### New Capabilities

### Modified Capabilities

- `storage/production-rocksdb`: Mako transaction execution and retirement of physical RocksDB backups.
- `storage/control-plane-sqlite`: retire physical backup/restore, retain intact-volume recovery.
- `operations/public-beta-environment`: retire backup jobs and backup admission requirements.
- `cloud/developer-database-workspace`: reject retired physical restore requests and remove client controls.
- `cloud/operator-control-center`: disable physical recovery creation and promotion.
- `identity/developer-registration` and `identity/operator-authentication`: retain intact-volume authority recovery without physical backup/restore promises.
- `storage/document-engine`: relaxed read views and explicit uncertain transaction outcomes.

## Impact

Cloud storage adapter, backup module and operations CLI, Cargo/build integration,
production storage qualification, domain integration and books. Mako engine
changes have a separate plan in its repository. SQLite remains a separate
control-plane engine; SQLite physical backup/restore is also retired by explicit user instruction.
