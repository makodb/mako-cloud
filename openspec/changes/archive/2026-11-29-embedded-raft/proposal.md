# Embedded Raft replication

Cloud currently embeds Mako with a local log. Add opt-in Raft configuration while
keeping every service replica linked to its own Mako instance. Followers must
remain alive to replicate; only the current recovered leader serves storage
requests and initiates database-dependent background work. Preserve local mode,
durability checks, corruption fencing, and uncertain-commit identity.

The user approved implementation. SQLite replication, remote database clients,
child-process storage daemons, and production rollout are outside this change.
