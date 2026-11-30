## MODIFIED Requirements

### Requirement: Local RocksDB is the production storage backend
Every production service whose authority is explicitly defined as RocksDB-owned SHALL store its ordered key-value state in an embedded Mako transactional database with RocksDB persistence on a dedicated persistent volume. Control-plane-owned identity and management state MUST instead use the dedicated SQLite control authority and MUST NOT open or duplicate that state in RocksDB. The platform MUST NOT accept a distributed-adapter backend, endpoint, namespace, or credential in production configuration. Each RocksDB path MUST have exactly one owning service process, while tenant separation continues to be enforced by encoded project and environment keyspaces.

#### Scenario: Production service starts with local storage
- **WHEN** a production data-plane, edge, telemetry, or other explicitly RocksDB-owned service is configured with an available dedicated RocksDB volume
- **THEN** it opens that database as its sole production key-value backend and reports the owned path without exposing secret or tenant data

#### Scenario: Production control plane starts
- **WHEN** the production control-plane service starts with its configured SQLite control authority
- **THEN** it does not require or open a control-plane RocksDB path while tenant RocksDB ownership remains unchanged

#### Scenario: Distributed backend configuration is supplied
- **WHEN** production configuration supplies a distributed adapter, remote endpoint, or adapter credential
- **THEN** startup fails with a non-sensitive configuration diagnostic instead of contacting or falling back to that backend

#### Scenario: A second process opens an owned database
- **WHEN** another process attempts to open a RocksDB path already owned by a running service
- **THEN** the second process fails readiness and cannot serve reads or writes

### Requirement: Production writes use synchronous durability
Production SHALL use Mako OCC+2PC with synchronous decision-log durability,
RocksDB integrity checks and verified write-ahead-log tracking. A mutation MUST be
acknowledged only after its atomic document, index, idempotency, change-log, and
sequencer state satisfies that durability mode. Production configuration MUST
NOT downgrade the minimum durability below synchronous.

#### Scenario: Acknowledged write survives restart
- **WHEN** a production mutation is acknowledged and the owning process restarts on the same persistent volume
- **THEN** the document revision, change record, idempotency outcome, and acknowledged commit high water remain observable

#### Scenario: Production requests weaker durability
- **WHEN** production configuration or a call site requests memory-only or asynchronous durability
- **THEN** the effective write remains synchronous or startup fails before traffic is accepted

### Requirement: Recovery is single-node and operator controlled
Crash recovery on the same volume SHALL use RocksDB recovery followed by Mako
sequencer and acknowledged-high-water recovery. Node replacement SHALL use an operator-approved transfer of the complete fenced original volume,
including the Mako transaction log. The platform MUST NOT advertise automatic failover, active-active
writes, shared-database multi-process access, or zero-downtime storage-node
replacement.

#### Scenario: Process crashes with an intact volume
- **WHEN** the owning process crashes and restarts with its intact volume
- **THEN** RocksDB and sequencer recovery complete before readiness and no acknowledged partial mutation becomes visible

#### Scenario: Storage node is permanently lost
- **WHEN** the original volume is unavailable after node loss
- **THEN** writes remain unavailable because this release provides no physical backup restore or automatic replacement

### Requirement: Local storage health and capacity are observable
Production SHALL expose non-sensitive metrics and alerts for database open
state, lock failures, disk capacity, write stalls, compaction pressure, I/O
errors, corruption signals, transaction-log readiness and sequencer recovery. Operators SHALL have tested procedures for capacity
expansion, graceful shutdown, intact-volume recovery and corruption response.

#### Scenario: Disk approaches the configured safety threshold
- **WHEN** free capacity falls below the warning or critical threshold
- **THEN** operators receive an alert identifying the affected service and volume before RocksDB exhausts the filesystem

#### Scenario: RocksDB reports possible corruption
- **WHEN** an integrity check or database operation reports corruption
- **THEN** the service fails readiness, stops accepting mutations, and directs operators to the documented recovery procedure

### Requirement: Release qualification targets the supported topology
Release qualification SHALL exercise local RocksDB conformance, synchronous
acknowledgement durability, crash and restart recovery, refusal of retired backup commands, disk and I/O failures, compaction and retention,
load, and acknowledged-high-water verification. A production distributed
adapter and distributed-network fault suite SHALL NOT be release prerequisites
while the supported production topology remains local RocksDB.

#### Scenario: Production release candidate is evaluated
- **WHEN** a release candidate completes the local RocksDB production qualification suite on representative persistent storage
- **THEN** its measured durability, recovery, integrity, capacity and latency results determine release eligibility without a distributed-adapter result

## REMOVED Requirements

### Requirement: Consistent backup artifacts are verifiable
**Reason**: Physical RocksDB backup/restore is retired by explicit product decision.
**Migration**: Keep the original volume and its transaction log. Removed commands must fail before touching files; no replacement checkpoint export is provided.

### Requirement: Restore proves high water and tenant isolation
**Reason**: Physical RocksDB backup/restore is retired by explicit product decision.
**Migration**: Keep the original volume and its transaction log. Removed commands must fail before touching files; no replacement checkpoint export is provided.

