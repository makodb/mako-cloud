## Context

Cloud uses a small Rust RocksDB adapter and atomic conditional writes. Mako
already provides those operations through OCC+2PC and durable HLC read views.
See proposal.md for the requested backup retirement.

## Goals / Non-Goals

Use the same engine for Cloud production and integration tests. Preserve SQLite
as the control-plane authority and preserve owned-volume startup checks.
Physical RocksDB and SQLite backup/restore export is removed. Mako's internal recovery
checkpoints and Raft snapshots remain implementation details.

## Decisions

- Use a sibling Mako checkout as the Cargo path dependency, with both roots
  mounted into the build container. Keep upstream RocksDB only for offline
  native-file tools and fixtures, sharing Mako's maintained crate version.
- Run compare-and-write with ordinary certified OCC+2PC. The adapter never reads
  historical values inside that transaction, so remove its transaction snapshot
  option. Retry only definite aborts; resolve uncertain saved identities before
  reporting success or allowing the operation to be repeated.
- Raw iterators page through a retained HLC/routing boundary. Each page owns a
  short read-only attempt, with bytewise exclusive continuation in either
  direction. Keep memory bounded without a total-range row cap.
- Standalone point reads and health probes use short read-only HLC views, without
  write certification. CAS conditions still enter the certified transaction.
- Support 1 MiB direct RocksDB keys, including Cloud's escaped compound indexes.
  The optional Masstree engine retains its 1 KiB native key limit.
- Retain 10,000-operation Cloud batch support within Mako's 32 MiB byte budget.
  Read real RocksDB health properties; do not replace them with invented zeros.
- Remove physical backup APIs, command handlers and current release promises.
  Preserve original qualification evidence as historical records.
- Advertise retained-version views rather than stable snapshots. Keep atomic
  writes and OCC checks; never treat an HLC as a globally closed timestamp.

## Risks / Trade-offs

- Historical versions have no GC yet; document growing disk usage.
- A routing change invalidates old read handles; propagate the error.
- Portable builds require both checkouts; document and test that layout.
- A lost commit reply can conceal success; retain and resolve the transaction
  identity instead of retrying a possibly committed body.

## Migration Plan

Build both repositories together, qualify storage and application integration,
with the embedded single-shard configuration. Live deployment is separate. Existing native rows
remain adoptable. Keep data and Mako's decision log together during any volume
move. This work does not advertise disaster recovery after permanent volume loss.
