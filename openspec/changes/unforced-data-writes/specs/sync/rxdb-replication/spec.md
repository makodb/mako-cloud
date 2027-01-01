## MODIFIED Requirements

### Requirement: Idempotent retry behavior
Pull and push operations SHALL be safe to retry after timeouts or connection loss. While the mutation and its receipt survive, repeating a successfully committed pushed revision MUST NOT create an additional document revision or duplicate change event.

#### Scenario: Push response is lost
- **WHEN** a client retries the same pushed document revision after the first response is lost and the receipt survives
- **THEN** the server returns the outcome of the original mutation without committing it again

### Requirement: Conflict-aware push replication
The push API SHALL accept bounded batches containing each new fork state and its optional assumed master state. It SHALL commit each authorized, non-conflicting row atomically and return the current readable master state for rows whose assumption is stale, allowing RxDB to run its configured client conflict handler. A missing master for an assumed live document SHALL be represented by a deleted state based only on the submitted document. An unreadable master MUST remain protected.

#### Scenario: Assumed master matches
- **WHEN** an authorized pushed row names the current master state
- **THEN** the server commits the new state and reports no conflict for that row

#### Scenario: Assumed master is stale
- **WHEN** an authorized pushed row names an older master state
- **THEN** the server leaves the master unchanged and returns its current state as a conflict

#### Scenario: Push is not authorized
- **WHEN** policy denies a create, update, or delete in a push batch
- **THEN** that row is not committed and the client integration emits a non-retryable authorization error without returning protected master content

## ADDED Requirements

### Requirement: Saved replication positions survive loss of the local tail
A valid unexpired checkpoint or live cursor from before a machine failure SHALL resume with unchanged scope and token format, including when its position exceeds the last surviving change. The client MUST be able to retrieve all subsequent visible changes through normal checkpoint pull.

#### Scenario: An old checkpoint is ahead of surviving data
- **WHEN** a client resumes pull or live replication from a saved position after the server loses newer writes
- **THEN** the server accepts the position and returns every subsequent visible change in order, with the usual catch-up signal for a reconnecting live cursor

#### Scenario: The next edit assumes a lost create
- **WHEN** a client edits a document whose acknowledged create disappeared in the lost tail
- **THEN** it receives a normal conflict with a deleted master carrying the submitted primary key and can run its existing conflict handler

#### Scenario: A replacement reuses a lost mutation ID
- **WHEN** a machine failure loses a document and its receipt and a replacement uses the same document and mutation IDs
- **THEN** the replacement has a different opaque revision and an edit naming the lost revision conflicts with the replacement

#### Scenario: A client resumes after an exact-lease upgrade
- **WHEN** an earlier service issued an exact lease, stored a receipt and returned a checkpoint before upgrade
- **THEN** a retry replays that receipt, the old revision remains valid for the next edit and the old checkpoint returns the edit
