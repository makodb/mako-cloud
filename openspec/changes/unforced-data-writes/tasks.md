## 1. Storage and services

- [x] 1.1 Honor WAL and Sync in batch and conditional writes, with truthful volume, readiness, deployment and capability checks.
- [x] 1.2 Use WAL for ordinary writes and preserve forced boundaries for structural, cross-store and single-use decisions.

## 2. Replication continuity

- [x] 2.1 Reserve positions ahead per local environment and close abandoned gaps before serving without changing live gap checks.
- [x] 2.2 Return an RxDB-compatible conflict for a missing master and preserve authorization checks.
- [x] 2.3 Test shared leases, repeated recovery, process kill and real journal cuts, including old pull and live tokens.
- [x] 2.4 Bind new local revisions to reserved positions and test reuse of a lost mutation ID and upgrade from exact leases.

## 3. Contracts and verification

- [x] 3.1 Sync capability specs, traceability, both books and contributor storage guidance.
- [x] 3.2 Run host formatting, lint, tests, smoke, documentation and spec checks. Record outstanding container gates.
- [x] 3.3 Compare alternating release pushes with one and eight clients. Restore the original engine pin and lock.
