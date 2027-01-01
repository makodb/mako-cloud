## MODIFIED Requirements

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
Startup SHALL check the log for unresolved internal writes before serving.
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

## ADDED Requirements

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
