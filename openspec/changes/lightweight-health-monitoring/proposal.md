# Repair lightweight test-site health monitoring

The services already answer private liveness and readiness requests. The live
monitoring configuration still expects retired backups, and the Service Health
dashboard queries an unpublished metric. Old samples can also remain green if
the collector stops.

Use the existing readiness collector for health cards, gate them on sample
freshness and exporter health, replace obsolete restore evidence with a collector
alert, and install the current monitoring configuration on the test site.
