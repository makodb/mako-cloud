## Context

Each Mako-backed service owns one journal. Its local engine returns after the OS accepts the journal bytes and the transaction is applied. A process kill leaves those bytes intact. A kernel crash or power failure can discard a suffix. Each surviving decision replays as a whole. A synchronous commit forces its own decision and every preceding decision in that journal. Other journals have independent failure boundaries.

## Goals / Non-Goals

Keep disk barriers off ordinary pushes while preserving old clients, the control plane's authority and single-use decisions. Keep the existing API, key encoding, volume version, SQLite settings, Raft durability, readiness checks and release thresholds. There is no operator switch or time bound on data loss.

## Decisions

### Reuse the existing lease key

Pull and live reject checkpoints ahead of committed high water. Lowering a checkpoint or waiting for the server to catch up would silently skip new writes at reused positions. An incarnation would require old clients to reset local state, including unsent edits. RxDB persists an opaque token, Rational saves it per collection and the live stream can reconnect with a cursor. None needs a new token.

The service has one document engine per open database. All collections and writers for a project and environment share an allocator. Before it hands out a slice it forces the existing exclusive lease end ahead by at least 64 positions, covering the whole request. Slices are disjoint and a request spanning a boundary uses the previous remainder first. Live high water still stops at the first unresolved position. Replicas use exact leases under the term fence, with no in-memory range carried into another term.

Under the environment lock the allocator remembers the first unused position and the ends it read and tried to store. If an extension loses its reply, the next caller must read one of those two ends and successfully force the proposed end again, or a larger one for a larger request. Only then can it issue from the unchanged first unused position. Each retry records its own pair before awaiting the write. A definite comparison failure or any other end indicates a competing owner and blocks even smaller cached allocations until exclusive recovery.

At exclusive startup, after engine recovery and before admission, verify that every position through stored high water has exactly one terminal marker. Reject conflicting dispositions and invalid bounds. Preserve surviving commits beyond that prefix, including out-of-order ones. Mark each remaining hole below the saved lease end aborted in bounded writes, then publish high water through that end minus one. Use the existing marker encoding. A second interruption either preserves those markers or leaves work for the same recovery pass. Never guess the outcome of a pending engine transaction.

For each checkpoint position P ever exposed, a forced lease end E existed with P < E. Surviving lease ends cannot decrease below E. Recovery publishes at least E − 1, so any still-authorized, unexpired old checkpoint is admissible even before another write. The next allocation starts at or above E. A later change therefore sorts strictly after P. This also covers SQLite's webhook cursors. A larger high water includes aborts and does not prove that every former document survived.

### Choose the barrier at the dependency

| State | Decision and reason |
| --- | --- |
| Local documents, revisions, changes, index deltas, mutation receipts, terminal markers and ordinary high water | WAL. One atomic mutation includes its committed marker. A lost mutation loses its receipt with it. |
| Index work pages and import rows | WAL. Progress travels with local data. The successful administrative reply forces the preceding work before SQLite can finalize the job. |
| Control-plane provisioning, credentials, signing keys, grants, origins, domains, quotas, policies, collection and index definitions, bucket changes and removals | Force before confirming success. SQLite records the result. Keep one-time credential bytes atomic with the encrypted reply. |
| RPC nonce and idempotency claims, administrative response journal | Force claims before use and replies before success. Expired response cleanup can repeat. |
| New application sessions and refresh families | WAL. IDs are random. A missing session fails authentication and its refresh credential cannot create a replacement family. |
| Request IDs, quota reservations and throttle counters, audit and usage IDs, ordinary cleanup | WAL. These IDs deduplicate charges and observations within the retained prefix. Recent counters and digest guards can disappear. Expiry work can repeat. |
| Refresh rotation, replay and grace, sign-out, revocation sequences, user and environment authorization epochs | Force. Losing an invalidation could restore authority. Existing refresh retry rules still apply. |
| Identity, password, provider and account changes, magic and recovery links, exchange codes and explorer grant nonces | Force authority changes and single-use claims. OAuth flow nonces are random, and the provider controls authorization code redemption. |
| Application mail, buckets and uploads | Force handoff to the mail queue. Force object metadata before deleting old immutable bytes, including overwrites and bucket cleanup. Object addresses use sealed content digests and encryption uses random nonces. A failed publication can leave unreferenced bytes. |
| Webhook intake and deliveries | The forced response covers the feed. SQLite owns cursors, queued deliveries and retry state. A lost uncollected change can disappear. An already queued delivery keeps its identity. |
| Usage, log and export cursors | Telemetry batches commit rows and source offset together. Loopback emitters start a new source per process boot. Billing reads time ranges with per-query pagination. Log keys have a random suffix. Function collection stores time and count in SQLite. List and query cursors page by key. Explorer and export snapshot handles expire on restart. |
| Volume and accounting lifecycle | Force structural markers and registrations. Derived reconciliation progress can replay. A missing or mismatched clean-close fence triggers reconciliation. |

### Reconcile a lost document

A surviving readable master is the normal conflict result. A lost create leaves no master. RxDB requires a document on conflict, so return the submitted document with `_deleted: true` and no claimed server revision. This mirrors Rational's missing-master behavior, preserves composite keys, reveals no stored body and lets the next edit use the existing conflict handler. A protected master still returns a denial. The server cannot retract a lost edit from an idle device automatically.

Losing a receipt also frees the client mutation ID. Deriving a revision from just that ID and the document ID would let a stale edit overwrite a replacement made with the same pair. After checking for a surviving receipt, bind each new local revision to the request fingerprint and the reserved commit position. The fingerprint itself stays independent of that position. Retries still replay earlier receipts, and existing revisions remain valid until the document changes. The public token stays opaque and keeps its encoding.

## Risks / Trade-offs

- More positions are consumed on restart. The usual unused tail is under 64 positions per active environment. Batch repair and scan limits bound individual operations.
- A lost receipt can make a retry a new mutation. Reconcile uncertain outcomes against surviving data and external effects. Any observed loss under an existing release test still fails that test.
- Independently restarting an emitter against a reverted telemetry store requires a fresh source. Restart all co-located producers after machine loss.

## Migration Plan

Deploy with the engine that implements explicit synchronous barriers. Fence the old owner and activate the complete volume with the incoming release. Existing exact lease ends and checkpoints work unchanged. Old in-flight positions with no terminal decision become aborts after engine recovery. The existing ordered prefix check needs no extra writes on a fully published environment. A hole adds two suffix cursors, bounded batches of missing markers and one forced high-water update per affected environment. No document scan or per-table repair is needed.

For rollback, drain and fence the writer. The release operation selects the older release while stopped and runs activation with the outgoing newer storage tool. That step finishes recovery before the compatible earlier reader starts. Bypassing it can strand the old reader at an unused position. Never switch to a stale copy.
