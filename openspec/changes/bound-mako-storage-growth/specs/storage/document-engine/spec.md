## ADDED Requirements

### Requirement: Snapshot and storage session expiry
An active Mako read view SHALL retain its versions until released or expired.
Once the maximum age is exceeded, storage SHALL return a retryable snapshot error
and release the view's hold on cleanup. An expired storage session SHALL
produce a distinct retryable error. Expiry MUST NOT authorize replay of an
unresolved write.

#### Scenario: A read outlives its snapshot
- **WHEN** a query holds a snapshot beyond the configured maximum age
- **THEN** the caller receives a retryable snapshot error and must restart the query with a fresh view
- **AND** an export worker that loses its view discards the partial generation and restarts from the first page

#### Scenario: The engine session has expired
- **WHEN** storage reports an expired session
- **THEN** the adapter distinguishes it from an abort and preserves uncertainty about any unresolved commit
