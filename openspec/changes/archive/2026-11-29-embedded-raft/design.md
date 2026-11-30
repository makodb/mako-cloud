# Design

The existing RocksDB-compatible API opens an embedded replica from validated
group, node, peer and listener settings. Each process has a private data/log
directory. Mako exposes observed status separately from a fresh authority check.
Cloud distinguishes replica liveness, catch-up and application serving readiness.

Accounting and sequencer recovery run after leadership is established and before
serving. A new term invalidates cached initialization. Followers do not perform
leader-only health probes or writes. Quorum checks and existing transaction term
fences protect against a stale local leader observation. Background effects retain
their durable claim/idempotency rules; a role notification alone is not fencing.

Replication settings are per service/database group, not a global site leader.
Existing private service endpoints and HTTP readiness allow routing to leaders.
Control-plane SQLite remains unchanged. Membership reuses Mako's Raft protocol.
Offline seed tooling must preserve the original directory and refuse unsafe
conversion, live owners, divergent identities and unresolved transactions.
