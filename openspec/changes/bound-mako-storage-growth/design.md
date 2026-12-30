## Context

Cloud owns a volume per Mako service replica. The engine now gives a single server a persistent group identity and can transfer its own checkpoint to a learner. It also bounds row history, log entries and completed transaction records.

## Goals / Non-Goals

Preserve acknowledged data, the leadership gate and the synchronous write contract. Give operators bounded cleanup, recovery diagnostics and a path from one server to three. This work excludes data migration, SQLite changes, deployment and changes to application retention.

## Decisions

- Give fresh volumes an explicit first-creation state. A provisioned or active volume requires its image and journal before engine open. Bump the tenant volume format and refuse older markers before touching storage.
- Configure service opens with checked settings. Offline recovery retains history and leaves the stored checkpoint threshold unchanged. Pool tenants share one history window. Keep the read lifetime independent of the transaction lock timeout.
- Pass the full engine-issued identity back to resolution. Expiration of an old result cannot establish an abort. Return safe retry instructions for expired read views and fresh operations.
- Reopen an existing single server as its own initial voter. Add a learner with both IPv4 addresses, inspect its progress and request engine promotion using the observed term and membership index. Each server retains its bootstrap file.
- Measure physical row versions and retained journal bytes separately. Use a fixed set of document keys to isolate storage cleanup from application changes and receipts.

## Risks / Trade-offs

A longer window costs disk and cannot recover retired history. A slow query may need a new view. A two-voter group requires both servers until a third joins. Rollback needs a release that understands the new volume format.
