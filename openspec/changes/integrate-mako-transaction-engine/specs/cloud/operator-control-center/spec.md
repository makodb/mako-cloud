## MODIFIED Requirements

### Requirement: Backup and recovery control
Physical database backup/restore SHALL be retired for RocksDB and SQLite. Operator recovery creation and promotion SHALL remain disabled regardless of legacy environment flags. Historical evidence MAY be inspected but MUST NOT be presented as a current recovery guarantee. Intact-volume log recovery and service restart remain supported.

#### Scenario: Operator starts a restore workflow
- **WHEN** an entitled operator attempts physical restore creation or promotion
- **THEN** the system rejects the retired workflow without executing a storage operation

#### Scenario: Selected backup is not verified
- **WHEN** an operator selects historical backup evidence
- **THEN** inspection grants no authority to restore or promote it

