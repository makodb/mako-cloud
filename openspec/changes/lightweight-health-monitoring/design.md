# Design

Keep the existing private endpoints, one-minute collector, node exporter,
Prometheus and authenticated Grafana. No new database requests or public endpoints
are needed. Healthy requires current process/readiness observations and a working
exporter. Expired or absent observations are unknown.

Test alert transitions and the actual dashboard expressions with Prometheus's
own evaluator and synthetic time series. Deploy monitoring files separately from
application binaries, validate before reloading, and record their exact hashes.
