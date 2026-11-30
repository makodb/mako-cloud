## ADDED Requirements

### Requirement: Intact-volume recovery and rollback are qualified
The beta environment SHALL provide no physical database backup or restore. Operators SHALL qualify intact-volume restart, acknowledged high water, tenant isolation and format-compatible rollback for the exact Mako release. Loss of the original volume MUST remain unavailable without an empty fallback.

#### Scenario: Operator performs the beta recovery drill
- **WHEN** an operator restarts a fenced owner on its complete volume and executes the rollback matrix
- **THEN** readiness, tenant-boundary, audit and rollback evidence are recorded without destroying the original volume

### Requirement: Retired backup automation stays disabled
Both RocksDB and SQLite physical backup schedules SHALL remain stopped and disabled across convergence. Legacy jobs SHALL be masked and their executables removed. Retained historical artifacts MUST NOT be deleted by retirement. Admission SHALL check readiness, integrity, TLS/HSTS, route isolation, authentication, authorization, audit and emergency controls without requiring retired backup metrics.

#### Scenario: Deployment converges after retirement
- **WHEN** configuration converges on an installation with legacy backup jobs
- **THEN** those jobs remain stopped and masked and no backup runner can execute


## REMOVED Requirements

### Requirement: Backups and rollback are exercised off the live paths
**Reason**: Physical database backup/restore is retired.
**Migration**: Preserve the intact owned volume; legacy commands and jobs are disabled.

### Requirement: Approved test preview can suspend scheduled backups
**Reason**: Physical database backup/restore is retired.
**Migration**: Preserve the intact owned volume; legacy commands and jobs are disabled.

