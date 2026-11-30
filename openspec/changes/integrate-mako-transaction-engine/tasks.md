## 1. Integration and API contracts

- [x] 1.1 Connect the production adapter to the sibling Mako crate and document the container build.
- [x] 1.2 Use certified compare-and-write with definite-abort retries and uncertain-outcome resolution.
- [x] 1.3 Use paged raw scans and support the configured batch capacity with explicit byte bounds.
- [x] 1.4 Report actual engine health and retain fail-closed volume/recovery checks.
- [x] 1.5 Advertise the relaxed retained-version snapshot contract explicitly.

## 2. Backup retirement

- [x] 2.1 Remove RocksDB and SQLite backup/restore APIs, checkpoint calls and CLI handlers.
- [x] 2.2 Replace current backup promises and release requirements with explicit unsupported behavior and intact-volume recovery checks.

## 3. Qualification and documentation

- [x] 3.1 Run container storage conformance, concurrency, scan/batch limits and crash/recovery tests.
- [x] 3.2 Run document, sync and affected service integration checks against Mako storage.
- [x] 3.3 Run strict lint/build checks, specs/traceability/docs validators and record the results.
- [x] 3.4 Update both books and complete the paired implementation plans.

## 4. Test-site deployment

- [x] 4.1 Reconcile the actual installed release and preserve its live-only fixes.
- [x] 4.2 Add restartable offline native-volume adoption with byte-exact inventories and fenced failure handling.
- [x] 4.3 Qualify migration, incremental accounting and the restored service behavior in containers.
- [x] 4.4 Build and stage the immutable release, migrate the stopped volumes and activate the services.
- [x] 4.5 Verify private readiness, public HTTPS, preserved data and retired backup jobs; record the release receipt.
