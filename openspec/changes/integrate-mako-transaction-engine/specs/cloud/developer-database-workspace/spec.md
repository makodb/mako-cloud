## MODIFIED Requirements

### Requirement: Tenant-scoped backup inventory
Physical database backup/restore SHALL be retired. The production developer backup inventory SHALL return no currently restorable artifacts. Historical request records MAY remain visible only within their authorized project scope and MUST NOT imply current backup coverage.

#### Scenario: Developer views verified backups
- **WHEN** an authorized developer opens backups for an environment
- **THEN** the workspace identifies physical backup/restore as retired and offers no restore form

### Requirement: Guarded developer restore request
Physical restore requests SHALL be rejected without creating a job. Authenticated callers of the retired endpoint SHALL receive HTTP 501 with non-retryable advice. CLI and console flows MUST NOT offer new physical restore requests.

#### Scenario: Developer requests a recovery environment
- **WHEN** a developer invokes the retired physical restore endpoint
- **THEN** the system reports unsupported and creates no recovery job

#### Scenario: Developer requests in-place restore
- **WHEN** a developer attempts to overwrite an existing environment from a physical backup
- **THEN** the system rejects the request without touching stored data

