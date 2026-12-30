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

### Requirement: Interrupted reads and unresolved writes
Standalone point reads SHALL return only a fully validated answer and SHALL
leave no saved decision or pending transaction. An interrupted read MAY repeat
within the engine's ten-second deadline. A caller MUST be able to distinguish
an exhausted read from a write whose outcome is unknown.

#### Scenario: An interrupted point read runs out of time
- **WHEN** the engine cannot finish a current read of one or more keys within the retry budget
- **THEN** storage returns a retryable unavailable error with no transaction ID and no partial values
- **AND** the caller can repeat the whole read without resolving a transaction

#### Scenario: Resolution of a write is interrupted
- **WHEN** storage cannot resolve the original identity after losing a commit reply
- **THEN** the write outcome stays unknown and the adapter does not repeat the transaction body
