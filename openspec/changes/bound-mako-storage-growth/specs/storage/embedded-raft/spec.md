## MODIFIED Requirements

### Requirement: Replica configuration is explicit and bounded
Replication SHALL validate group, replica, voters and distinct peer endpoints.
Raft and transaction addresses MUST use numeric IPv4 and a nonzero port.
Control-plane SQLite SHALL NOT accept these settings. No remote database backend
or application transaction socket SHALL be introduced.

#### Scenario: Replica configuration is validated
- **WHEN** an operator supplies a replica configuration
- **THEN** invalid identities, voters, non-IPv4 addresses, duplicate endpoints and unknown fields are rejected

## REMOVED Requirements

### Requirement: Durable application state survives replica changes
**Reason**: Offline replica copies cannot preserve the new journal identity.
**Migration**: Grow the existing journal using the empty learner procedure below.

## ADDED Requirements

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
- **AND** after three election timeouts without contact the isolated voter reports why it is unhealthy and cannot serve, and the surviving voters recover health after contact resumes

#### Scenario: Recovery worker exits unexpectedly
- **WHEN** the recovery worker unwinds after publishing a serving term
- **THEN** admission is revoked and its companion worker is signalled to stop

### Requirement: Membership changes distinguish refusal from uncertainty
The operator interface SHALL identify a repeatable refusal and SHALL report
an uncertain membership outcome without advising automatic replay. A group
that commits a change to one voter SHALL allow that voter to recover and serve.

#### Scenario: An offline learner cannot be promoted
- **WHEN** the promotion deadline expires while the learner is offline and the change has not been submitted
- **THEN** the operator receives a retryable Busy response with the learner's entries and bytes behind and the voter set stays unchanged

#### Scenario: A membership reply cannot confirm the decision
- **WHEN** a membership change may have committed
- **THEN** the operator receives a non-retryable Incomplete response and must inspect committed membership on the recovered leader

#### Scenario: A two-voter group removes its leader
- **WHEN** both voters participate in removing the leader and the survivor learns the committed decision
- **THEN** the remaining voter serves alone with the original group identity and acknowledged data and accepts new writes
