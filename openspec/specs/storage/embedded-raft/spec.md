# Embedded Raft specification

## Purpose

Run every Mako-backed Cloud replica as an application process linking Mako and
owning its own RocksDB volume, while preserving the existing local default.

## Requirements

### Requirement: Replica configuration is explicit and bounded
Replication SHALL validate group, replica, voters and distinct peer endpoints.
Raft and transaction addresses MUST use numeric IPv4 and a nonzero port.
Control-plane SQLite SHALL NOT accept these settings. No remote database backend
or application transaction socket SHALL be introduced.

#### Scenario: Replica configuration is validated
- **WHEN** an operator supplies a replica configuration
- **THEN** invalid identities, voters, non-IPv4 addresses, duplicate endpoints and unknown fields are rejected

### Requirement: Followers stay live without serving
A healthy follower SHALL open before election. Serving SHALL require current
leadership and application recovery. The HTTP transport SHALL reject application
requests before handler or middleware side effects when admission is closed.

#### Scenario: Follower HTTP requests are fenced
- **WHEN** a healthy follower receives health, readiness and mutation requests
- **THEN** liveness succeeds, readiness and mutation return unavailable, and the mutation handler does not run

#### Scenario: Data-plane graph starts before quorum
- **WHEN** the first configured data-plane replica starts without a majority
- **THEN** its graph opens, storage admission remains closed, and it can shut down cleanly

### Requirement: Durable application state survives in-place replica changes
A new leader SHALL recover accounting and sequencers before serving. Acknowledged
atomic writes SHALL survive leader loss while quorum is retained. Membership
changes SHALL require the expected term and membership index. A single server
SHALL retain its group and journal when adding an empty learner. The engine
SHALL transfer its snapshot and promote only a sufficiently current, responsive
learner. Operator status SHALL report committed endpoints, learner progress and
the reason a stalled replica cannot advance.

#### Scenario: Application replicas grow in place and replace a voter
- **WHEN** a single server adds two empty learners, promotes them, loses leaders and quorum, restarts peers and replaces a voter
- **THEN** original rows and acknowledged transactions survive, sequencer recovery precedes serving, isolated writes fail, and stale membership edits are rejected

#### Scenario: Recovery worker exits unexpectedly
- **WHEN** the recovery worker unwinds after publishing a serving term
- **THEN** admission is revoked and its companion worker is signalled to stop
