# Tasks

- [x] Complete the linked Mako options, status and membership contracts.
- [x] Add validated Cloud replication configuration with local defaults.
- [x] Make storage startup and accounting safe for followers and new leaders.
- [x] Separate replica liveness from serving readiness in all Mako-backed services.
- [x] Gate recovery/background tasks on current authority and durable claims.
- [x] Add bootstrap/membership operational entry points and documentation.
- [x] Run isolated lifecycle/config tests and three-process embedded failover tests.
- [x] Update specs, traceability and books; record development validation limits.

## Validation

Mako facade: 50 cases passed in fresh processes. Cloud: 224 cases passed in fresh
processes against published Mako revision `8fbd6501385c17e5cdbff9dd568dbb2bd5877a2a`.
Workspace check, formatting, strict Clippy, documentation links and all 338
traceability scenarios passed. See `docs/evidence/embedded-raft/README.md`.
No deployment or performance qualification was performed.
