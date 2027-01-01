## RENAMED Requirements

- FROM: `### Requirement: Production writes use synchronous durability`
- TO: `### Requirement: Production writes use explicit durability boundaries`

## MODIFIED Requirements

### Requirement: Production writes use explicit durability boundaries
Production SHALL use Mako OCC+2PC, RocksDB integrity checks and verified write-ahead logging. An ordinary local write SHALL return only after the OS accepts the journal bytes and the transaction is applied. Process death MUST preserve acknowledged writes. A power failure or kernel crash MAY discard a suffix of complete unforced transactions with no fixed loss bound. A successful synchronous write MUST force itself and all earlier decisions in that journal. Replicated groups MUST always force. Services MUST NOT offer a durability switch.

#### Scenario: Acknowledged write survives restart
- **WHEN** a production mutation is acknowledged and the owning process restarts on the same persistent volume
- **THEN** the document revision, change record, idempotency outcome, and acknowledged commit high water remain observable

#### Scenario: Production requests weaker durability
- **WHEN** a call site requests memory-only acknowledgement or an operator supplies a durability override
- **THEN** the write receives at least OS journal acknowledgement and an unsupported override is rejected before traffic is accepted

### Requirement: Storage readiness fails closed
A stateful service MUST remain unready until its configured RocksDB path opens
successfully and the database proves the required point-read, ordered-scan,
snapshot, atomic-batch, conditional-write, health, and durability semantics.
Readiness SHALL distinguish the service minimum from the strongest supported acknowledgement and verify process-restart durability. Local volume checks MUST NOT describe ordinary writes as synchronous.
The service MUST NOT create or select a temporary, in-memory, or empty fallback
database when the production path is unavailable or unhealthy.

#### Scenario: Persistent volume is unavailable
- **WHEN** the configured production path is absent, read-only, out of capacity, locked, or cannot be opened safely
- **THEN** readiness fails with an operator-safe diagnostic and no data-plane request is served

#### Scenario: Required storage semantic fails
- **WHEN** startup qualification cannot verify a required atomicity, snapshot, ordering, or durability semantic
- **THEN** the service remains unready and identifies the failed semantic without exposing stored values

### Requirement: Recovery is single-node and operator controlled
For a single server, crash recovery on the same volume SHALL use RocksDB and
Mako log recovery followed by sequencer and acknowledged-high-water recovery.
Startup SHALL check the log for unresolved internal writes and verify the surviving prefix before serving. A recovered high water includes aborted positions and MUST NOT be used as proof that a previously acknowledged document survived a machine failure.
Physical replacement MUST use an operator-approved transfer of the complete
fenced original volume including the journal. A replicated service SHALL
instead follow storage/embedded-raft for quorum failover and voter replacement.
Neither topology permits active-active writes, shared-directory multi-process
access or a guarantee of zero-downtime storage-node replacement.

#### Scenario: Process crashes with an intact volume
- **WHEN** the owning process crashes and restarts with its intact volume
- **THEN** RocksDB and sequencer recovery complete before readiness and no acknowledged partial mutation becomes visible

#### Scenario: Storage node is permanently lost
- **WHEN** a single server loses its original volume
- **THEN** writes remain unavailable because this release provides no physical backup restore or automatic replacement

### Requirement: Release qualification targets the supported topology
Release qualification SHALL exercise local RocksDB conformance, local WAL and synchronous
acknowledgement, process death, machine-failure prefix recovery and restart, refusal of retired backup commands, disk and I/O failures, compaction and retention,
load, and acknowledged-high-water verification. A production distributed
adapter and distributed-network fault suite SHALL NOT be release prerequisites
while the supported production topology remains local RocksDB.

#### Scenario: Production release candidate is evaluated
- **WHEN** a release candidate completes the local RocksDB production qualification suite on representative persistent storage
- **THEN** its measured durability, recovery, integrity, capacity and latency results determine release eligibility without a distributed-adapter result

## ADDED Requirements

### Requirement: Machine failure preserves externally relied-on decisions
On a single server, a successful control-plane mutation and its response journal MUST be forced before SQLite can record success. Security revocations, authorization epochs, single-use decisions and metadata required by another durable store MUST survive machine failure. Structural volume changes MUST remain forced.

#### Scenario: Power fails after a forced decision
- **WHEN** the journal loses later unforced transactions
- **THEN** the forced decision and preceding transactions remain intact while no partial mutation is visible

#### Scenario: A previously issued position loses its document
- **WHEN** a server reopens after a machine failure with the reserved lease intact and a shorter change log
- **THEN** it preserves surviving commits and covers every abandoned position with an abort before becoming ready
