## MODIFIED Requirements

### Requirement: Backing-store conformance contract
The document engine SHALL depend on an internal backing-store contract that provides byte-key point reads and writes, lexicographically ordered bounded scans, retained-version read views with an HLC boundary, durable atomic write batches, and an atomic conditional-write primitive. Production SHALL satisfy that contract with embedded Mako OCC+2PC transactions over RocksDB opened on one exclusively owned persistent volume. The service MUST refuse data-plane traffic when the configured adapter cannot prove those semantics.

#### Scenario: Unsupported adapter is rejected
- **WHEN** a storage adapter lacks retained-version read views or atomic conditional writes
- **THEN** the document service fails readiness with a diagnostic naming the unsupported capability

#### Scenario: Production writes use synchronous RocksDB durability
- **WHEN** the production service commits a document mutation even if a call site requests weaker durability
- **THEN** RocksDB acknowledges it only after the document, revision, indexes, idempotency outcome, change record, and sequencer state satisfy synchronous durability

#### Scenario: Production storage is not ready
- **WHEN** the owned RocksDB volume is missing, locked, corrupt, read-only, below its critical capacity threshold, or fails a required semantic check
- **THEN** the document service remains unready and serves no data-plane traffic

#### Scenario: Production restarts on its owned volume
- **WHEN** the service restarts after acknowledging document mutations
- **THEN** it reopens the same volume and verifies the document state, change log, sequencer recovery, and acknowledged high water before becoming ready

#### Scenario: Production storage cannot open
- **WHEN** the configured production RocksDB path cannot be opened and verified
- **THEN** the service fails closed without creating or selecting a temporary, in-memory, or empty database

### Requirement: Durable acknowledgements and snapshot reads
An acknowledged mutation SHALL survive process restart according to the backing store's declared durability mode. Read views SHALL exclude versions newer than their captured HLC and retain older versions across updates and deletes. A late publication at an older HLC can appear in a later read. Queries and replication reads MUST NOT claim a globally closed boundary or an atomic cross-key snapshot. Certified conditional writes retain atomicity and conflict validation.

#### Scenario: Process restarts after acknowledgement
- **WHEN** the service acknowledges a durable mutation and then restarts
- **THEN** the committed revision and its change record remain observable

#### Scenario: Concurrent write occurs during a page read
- **WHEN** a document changes while a query page is being assembled
- **THEN** the page excludes versions newer than its HLC boundary, while late older publications may appear; no atomic cross-key view is promised
