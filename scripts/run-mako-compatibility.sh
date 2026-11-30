#!/usr/bin/env bash
# Run from the configured build container with sibling mako and mako-cloud trees.
# This correctness gate does not run weekly performance or soak campaigns.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
if [[ ! -f /.dockerenv && ! -f /run/.containerenv ]]; then
  echo "Run this gate in the build container with both source trees mounted." >&2
  exit 2
fi
engine_root="${MAKO_ENGINE_ROOT:-../mako}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-32}"
cargo check --locked --workspace --all-targets
cargo clippy --locked -p mako-storage --all-targets -- -D warnings
python3 "$engine_root/scripts/run_native_rust_tests.py" --manifest Cargo.toml   --package mako-storage --package mako-documents --package mako-sync
python3 "$engine_root/scripts/run_native_rust_tests.py" --manifest Cargo.toml --package mako-control-plane-service --package mako-data-plane-service --package mako-edge-gateway-service --package mako-telemetry-query-service
npm run typecheck
node --test packages/cli/test/observation.test.mjs packages/cli/test/parity.test.mjs apps/console/test/*.test.mjs
node --test scripts/test/release-backup-timers.test.js scripts/test/public-beta-preview-admission-guard.test.js
node scripts/validate-documentation.js
node scripts/validate-requirements-traceability.js
node scripts/validate-production-storage.js
node scripts/validate-observability-assets.js
node scripts/validate-alert-metric-producers.js
