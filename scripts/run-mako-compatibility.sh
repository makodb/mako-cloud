#!/usr/bin/env bash
# Run from the configured build container using Cargo's pinned Mako checkout.
# This correctness gate does not run weekly performance or soak campaigns.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
if [[ ! -f /.dockerenv && ! -f /run/.containerenv ]]; then
  echo "Run this gate in the configured build container." >&2
  exit 2
fi
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-32}"
engine_root="${MAKO_ENGINE_ROOT:-}"
if [[ -z "$engine_root" ]]; then
  engine_root="$(cargo metadata --locked --format-version=1 | python3 -c '
import json, pathlib, sys
packages = [p for p in json.load(sys.stdin)["packages"] if p["name"] == "mako-rocksdb"]
if len(packages) != 1:
    raise SystemExit("expected exactly one mako-rocksdb dependency")
print(pathlib.Path(packages[0]["manifest_path"]).resolve().parents[2])
')"
fi
if [[ ! -f "$engine_root/scripts/run_native_rust_tests.py" ]]; then
  echo "Mako native test runner missing from $engine_root" >&2
  exit 2
fi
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
