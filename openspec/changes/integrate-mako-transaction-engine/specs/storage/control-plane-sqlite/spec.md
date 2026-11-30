## ADDED Requirements

### Requirement: Control recovery uses the intact volume
The platform SHALL recover SQLite from its intact owned database and WAL. Physical backup, restore and promotion SHALL be unsupported. Retired commands MUST fail before modifying files.

#### Scenario: Control database restarts
- **WHEN** the owner restarts with its intact database and WAL
- **THEN** integrity and semantic recovery complete before readiness

#### Scenario: Retired control backup command is invoked
- **WHEN** an operator invokes backup, verify-backup, restore or promote
- **THEN** the CLI fails without changing the live database or target


## REMOVED Requirements

### Requirement: SQLite backup and recovery are independent
**Reason**: Physical database backup/restore is retired.
**Migration**: Preserve the intact owned volume; legacy commands and jobs are disabled.

