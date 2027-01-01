# Production RocksDB Specification

## Purpose

Define the safe and observable contract for running Mako Cloud production data
on exclusively owned, persistent local RocksDB databases.
## Requirements
### Requirement: Local RocksDB is the production storage backend
Every production service whose authority is explicitly defined as RocksDB-owned SHALL store its ordered key-value state in an embedded Mako transactional database with RocksDB persistence on a dedicated persistent volume. Control-plane-owned identity and management state MUST instead use the dedicated SQLite control authority and MUST NOT open or duplicate that state in RocksDB. The platform MUST NOT accept a distributed-adapter backend, endpoint, namespace, or credential in production configuration. Optional embedded Raft MAY replicate these local owners, as specified by storage/embedded-raft. Each RocksDB path MUST have exactly one owning service process, while tenant separation continues to be enforced by encoded project and environment keyspaces.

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

### Requirement: Persistent volume lifecycle is explicit
Production provisioning SHALL assign every stateful service an explicit,
non-ephemeral storage path and SHALL preserve that volume across ordinary
process and service restarts. Only first creation on an explicitly fresh volume
MAY initialize an empty database. Startup MUST refuse incompatible formats
unchanged. Destructive reinitialization, path replacement, and volume deletion
MUST require an explicit operator workflow and MUST NOT be triggered by an
ordinary restart or failed open.

#### Scenario: Service is restarted normally
- **WHEN** the deployment restarts a production stateful service
- **THEN** the replacement process mounts and opens the same volume before becoming ready

#### Scenario: Replacement starts without the prior volume
- **WHEN** a replacement process cannot mount the volume containing acknowledged state, or a provisioned volume has missing or empty data
- **THEN** it remains unready rather than initializing an empty production database

#### Scenario: Earlier storage format is present
- **WHEN** the service or operator tooling encounters an incompatible tenant volume
- **THEN** it reports an unsupported format and leaves the marker, image and journal untouched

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
Release qualification SHALL exercise local RocksDB conformance, local WAL and synchronous
acknowledgement, process death, machine-failure prefix recovery and restart, refusal of retired backup commands, disk and I/O failures, compaction and retention,
load, and acknowledged-high-water verification. A production distributed
adapter and distributed-network fault suite SHALL NOT be release prerequisites
while the supported production topology remains local RocksDB.

#### Scenario: Production release candidate is evaluated
- **WHEN** a release candidate completes the local RocksDB production qualification suite on representative persistent storage
- **THEN** its measured durability, recovery, integrity, capacity and latency results determine release eligibility without a distributed-adapter result

### Requirement: A corruption signal stops mutations until restart
After the first corruption error that RocksDB reports to any operation on an open database (a read, a scan, a snapshot read, a size or count walk, a write, or the health probe), the service that owns the database SHALL report storage health as unavailable and readiness as false, and SHALL refuse every mutation of that database with a non-retryable error. It SHALL keep serving reads, so that the volume can be inspected and preserved. The state SHALL last until the process is restarted and MUST NOT clear by itself. The readiness detail the service publishes SHALL name the documented recovery procedure and MUST NOT contain vendor error text, keys, values, or storage paths. An I/O error alone SHALL be counted and reported to its caller as retryable, and MUST NOT by itself fail readiness or refuse mutations.

#### Scenario: A read meets a damaged block
- **WHEN** a read on an open database returns a corruption error
- **THEN** readiness turns false with a detail that names the RocksDB incident runbook, and a write that follows is refused as non-retryable corruption without being attempted

#### Scenario: Reads continue after the signal
- **WHEN** a corruption signal has been recorded and a caller reads a key or opens a snapshot
- **THEN** the read is served, and the refused mutations are not counted as further corruption signals

#### Scenario: The state lasts until restart
- **WHEN** readiness is asked again after a corruption signal, and later the process is restarted on the same volume
- **THEN** readiness stays false for as long as the process runs, and the restarted process is ready until an operation meets corruption again

#### Scenario: An I/O error alone
- **WHEN** an operation returns an I/O error and no corruption has been signalled
- **THEN** the error is counted and returned as retryable, readiness stays true, and writes are still accepted

### Requirement: Cleanup limits apply per Mako database
Services SHALL validate and report the history window, maximum snapshot age
and applied log bytes per automatic checkpoint. Each database defaults to
600 seconds of history and a 600 second maximum snapshot age. At service
open the checkpoint threshold SHALL default to 2 GiB for a local store and
256 MiB for a configured Raft group, including one with a single voter.
An explicit checkpoint size SHALL override either default. The history
window MAY be zero. Age and checkpoint size MUST be positive.

#### Scenario: Existing settings omit cleanup limits
- **WHEN** a Mako service starts without cleanup overrides
- **THEN** it reports and applies the defaults for its topology, including on the first local open of a database with a saved 256 MiB threshold

#### Scenario: Invalid cleanup limit is supplied
- **WHEN** an operator supplies a malformed or out-of-range limit
- **THEN** startup rejects it with a diagnostic identifying the field

#### Scenario: Documents are overwritten with a short history window
- **WHEN** services repeatedly overwrite the same document keys on one server and on three replicas
- **THEN** row history and retained log size level off and the last acknowledged values remain readable

### Requirement: Machine failure preserves externally relied-on decisions
On a single server, a successful control-plane mutation and its response journal MUST be forced before SQLite can record success. Security revocations, authorization epochs, single-use decisions and metadata required by another durable store MUST survive machine failure. Structural volume changes MUST remain forced.

#### Scenario: Power fails after a forced decision
- **WHEN** the journal loses later unforced transactions
- **THEN** the forced decision and preceding transactions remain intact while no partial mutation is visible

#### Scenario: A previously issued position loses its document
- **WHEN** a server reopens after a machine failure with the reserved lease intact and a shorter change log
- **THEN** it preserves surviving commits and covers every abandoned position with an abort before becoming ready
