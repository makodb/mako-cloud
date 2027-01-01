## MODIFIED Requirements

### Requirement: Backing-store conformance contract
The document engine SHALL depend on an internal backing-store contract that provides byte-key point reads and writes, lexicographically ordered bounded scans, retained-version read views with an HLC boundary, durable atomic write batches, and an atomic conditional-write primitive. Production SHALL satisfy that contract with embedded Mako OCC+2PC transactions over RocksDB opened on one exclusively owned persistent volume. The service MUST refuse data-plane traffic when the configured adapter cannot prove those semantics.

#### Scenario: Unsupported adapter is rejected
- **WHEN** a storage adapter lacks retained-version read views or atomic conditional writes
- **THEN** the document service fails readiness with a diagnostic naming the unsupported capability

#### Scenario: Production writes use synchronous RocksDB durability
- **WHEN** a production transaction explicitly requires synchronous acknowledgement
- **THEN** the journal forces that transaction and all previous writes before success

#### Scenario: Production storage is not ready
- **WHEN** the owned RocksDB volume is missing, locked, corrupt, read-only, below its critical capacity threshold, or fails a required semantic check
- **THEN** the document service remains unready and serves no data-plane traffic

#### Scenario: Production restarts on its owned volume
- **WHEN** the service restarts after acknowledging document mutations
- **THEN** it reopens the same volume and verifies the document state, change log, sequencer recovery, and the surviving high water before becoming ready

#### Scenario: Production storage cannot open
- **WHEN** the configured production RocksDB path cannot be opened and verified
- **THEN** the service fails closed without creating or selecting a temporary, in-memory, or empty database

### Requirement: Ordered collection change log
The engine SHALL assign each committed mutation a stable, totally ordered change position within its project environment and SHALL support deterministic iteration by `(changePosition, documentId)`. A caller SHALL be able to capture a high-water position and enumerate all changes after a checkpoint through that high water without gaps or duplicates. Positions MUST never be reassigned, even when a machine loses acknowledged changes. While an owner is active, visibility MUST stop at an unresolved position. At exclusive recovery, missing or conflicting terminal markers in the published prefix MUST fail closed.

#### Scenario: Equal-time writes remain deterministic
- **WHEN** multiple document writes commit with indistinguishable wall-clock timestamps
- **THEN** their change positions still define one stable order for checkpoint iteration

#### Scenario: Iteration uses a fixed high water
- **WHEN** new writes occur while a caller iterates changes through a captured high-water position
- **THEN** the current iteration excludes those later writes and a subsequent iteration can retrieve them

### Requirement: Durable acknowledgements and snapshot reads
An acknowledged mutation SHALL survive process restart according to the backing store's declared durability mode. A local machine failure MAY lose the newest unforced mutations, each together with its receipt and change record. Read views SHALL exclude versions newer than their captured HLC and retain older versions across updates and deletes. A late publication at an older HLC can appear in a later read. Queries and replication reads MUST NOT claim a globally closed boundary or an atomic cross-key snapshot. Certified conditional writes retain atomicity and conflict validation.

#### Scenario: Process restarts after acknowledgement
- **WHEN** the service acknowledges a durable mutation and then restarts
- **THEN** the committed revision and its change record remain observable

#### Scenario: Concurrent write occurs during a page read
- **WHEN** a document changes while a query page is being assembled
- **THEN** the page excludes versions newer than its HLC boundary, while late older publications may appear; no atomic cross-key view is promised

## ADDED Requirements

### Requirement: Reservations cover every exposed checkpoint
Before issuing a local sequence position the service MUST force a reservation that covers it. Recovery SHALL retain surviving out-of-order commits and advance past abandoned positions before admitting traffic.

#### Scenario: Writers share a reservation boundary
- **WHEN** concurrent requests for one environment lease positions across multiple reservation boundaries
- **THEN** the leases are disjoint, unused reserved positions cannot be mutated or finalized, and the prefix advances only across committed or aborted positions

#### Scenario: An acknowledged marker is missing
- **WHEN** recovery finds a missing or conflicting terminal state at or below stored high water
- **THEN** it refuses readiness without inventing a replacement outcome

#### Scenario: Local document writes reach the operating system
- **WHEN** the production service acknowledges an ordinary local document mutation
- **THEN** the OS holds the journal decision for the atomic document, revision, index deltas, idempotency outcome, change record and committed position, and the server has applied it
