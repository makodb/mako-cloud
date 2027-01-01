## MODIFIED Requirements

### Requirement: Deployment preserves the local RocksDB production contract
Each RocksDB-owned Mako service SHALL have one exclusively owned persistent local RocksDB path with OS journal acknowledgement for ordinary local writes, forced structural and security writes, synchronous replication where enabled, fail-closed readiness, capacity reserves, and no memory or empty-database fallback. The control plane SHALL instead have one exclusively owned SQLite database path with full synchronous durability, migration identity, readiness, capacity reserves, and no browser, memory, empty-database, or RocksDB fallback. Every stateful path MUST be separate and survive ordinary service and VM restarts. A power failure or kernel crash MAY lose an unbounded tail of unforced transactions on a single server. The deployment MUST NOT claim multi-region durability, automatic storage failover, or uninterrupted availability during VM or disk loss.

#### Scenario: VM restarts normally
- **WHEN** the beta VM reboots with its persistent disks intact
- **THEN** RocksDB-owned services reopen their original databases, the control plane reopens its original SQLite authority, and each passes its own recovery checks before accepting affected traffic

#### Scenario: Persistent path is unavailable
- **WHEN** a RocksDB-owned service cannot open its configured path or prove acknowledged-high-water recovery
- **THEN** that service remains unready instead of creating an empty database or selecting another backend, while an independently healthy control plane can report and coordinate the incident

#### Scenario: SQLite control path is unavailable
- **WHEN** the control plane cannot open its configured SQLite path or prove schema, integrity, migration, and durable high-water readiness
- **THEN** control traffic remains unavailable instead of creating an empty database or falling back to RocksDB

### Requirement: Intact-volume recovery and rollback are qualified
The beta environment SHALL provide no physical database backup or restore. Operators SHALL qualify intact-volume restart, zero acknowledged loss on process death, consistent prefix and checkpoint recovery after machine failure, tenant isolation and format-compatible rollback for the exact Mako release. Loss of the original volume MUST remain unavailable without an empty fallback.

#### Scenario: Backups fall behind
- **WHEN** backups fail or the newest successful backup exceeds its age objective
- **THEN** operators are alerted, and public admission is not changed by the backup state

#### Scenario: Operator performs the beta recovery drill
- **WHEN** an operator restarts a fenced owner on its complete volume and executes the rollback matrix
- **THEN** readiness, tenant-boundary, audit and rollback evidence are recorded without destroying the original volume
