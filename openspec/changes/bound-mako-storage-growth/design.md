## Context

Cloud owns a volume per Mako service replica. The engine now gives a single server a persistent group identity and can transfer its own checkpoint to a learner. It also bounds row history, log entries and completed transaction records.

## Goals / Non-Goals

Preserve acknowledged data, the leadership gate and the synchronous write contract. Give operators bounded cleanup, recovery diagnostics and a path from one server to three. This work excludes data migration, SQLite changes, deployment and changes to application retention.

## Decisions

- Give fresh volumes an explicit first-creation state. A provisioned or active volume requires its image and journal before engine open. Bump the tenant volume format and refuse older markers before touching storage.
- Configure service opens with checked settings. Offline recovery retains history and leaves the stored checkpoint threshold unchanged. Pool tenants share one history window. Keep the read lifetime independent of the transaction lock timeout.
- Use a current read for a standalone key. The engine validates the full answer and can repeat an interrupted read within its ten-second budget. It saves no result. The embedded API translates `RouteChanged` to `TryAgain`. Return retryable `Unavailable` without another round of conflict retries. Explicit views and paged scans retain their original read boundary.
- Pass the full engine-issued identity back to resolution. Expiration of an old result cannot establish an abort. Return safe retry instructions for expired read views and fresh operations.
- Let the engine resolve its own pending startup writes from the log. Cloud still waits for application recovery and leader authority before serving.
- Reopen an existing single server as its own initial voter. Add a learner with both IPv4 addresses, inspect its progress and request engine promotion using the observed term and membership index. Each server retains its bootstrap file.
- Return `Busy` with the current learner gap when promotion times out before admission. On `Incomplete`, check committed membership before taking further action. When removing the leader of a pair, keep both peers available until the survivor learns the decision and serves alone.
- Measure physical row versions and retained journal bytes separately. Use a fixed set of document keys to isolate storage cleanup from application changes and receipts.

## Risks / Trade-offs

A longer window costs disk and cannot recover retired history. A slow query may need a new view. A two-voter group requires both servers to change membership. Rollback needs a release that understands the new volume format.
