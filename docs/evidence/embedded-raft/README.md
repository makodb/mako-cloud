# Embedded Raft development validation

Completed 2026-11-30 UTC in the `mako-build:merge` development container, with
Rust 1.97.1, native RocksDB 11.8.1 and 32 build jobs. Application processes used
loopback replication listeners and private database directories.

Mako revision: `8fbd6501385c17e5cdbff9dd568dbb2bd5877a2a`, published on `mako-dev`.
Cloud's manifest and lockfile pin all 22 Mako-sourced packages to that revision.
The final Cloud run used the published Git dependency without a sibling path
override. Native test scratch used the container's local `/tmp`.

| Check | Result | Evidence |
|---|---|---|
| Mako RocksDB facade, native and embedded replica cases | 50 passed in fresh processes | [Mako log](mako-facade.log.gz) |
| Cloud config, HTTP transport, storage, data-plane, edge and telemetry cases | 224 passed in fresh processes | [Cloud log](cloud-published.log.gz) |
| Cloud workspace and all targets | Passed | [Cloud log](cloud-published.log.gz) |
| Cloud Rust formatting and strict workspace Clippy | Passed | [Cloud log](cloud-published.log.gz) |
| Documentation and requirements traceability | 209 links and 338 scenarios passed | [Documentation log](documentation.log.gz) |
| Mako component inventory | Current | [Inventory log](component-inventory.log.gz) |

The process tests use independently linked application processes. They cover
opening without quorum, identical offline native seeds, per-term sequencer
recovery, acknowledged atomic writes across leader loss, refusal without quorum,
restart, catch-up, learner promotion/removal, stale membership compare-and-set
rejection and saved transaction outcomes. Separate tests cover follower graph
startup, HTTP admission before dispatch, follower shutdown and revocation of
admission when the recovery worker unwinds.

The Cloud native command was:

```sh
TMPDIR=/tmp python3 /path/to/mako/scripts/run_native_rust_tests.py \
  --manifest Cargo.toml --package mako-storage --package mako-data-plane-service \
  --package mako-edge-gateway-service --package mako-telemetry-query-service \
  --package mako-config --package mako-service-runtime --timeout 180
```

Mako ran the same runner with `--manifest crates/Cargo.toml --package mako-rocksdb
--features native-fixtures --timeout 180`. No proptest case counts were reduced.
An earlier Cloud run was interrupted during a slow NFS-backed differential test;
the recorded final run completed on local scratch.

These are development correctness results. They do not qualify WAN deployment,
failover latency, capacity, throughput or production soak behavior. The existing
Mako-engine release qualification blocker remains in place. No test-site or
production deployment was changed. SQLite replication and automatic Cloud-site
routing/failover remain outside this feature.
